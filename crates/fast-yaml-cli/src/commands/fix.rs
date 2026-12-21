//! `fy lint --fix` and `--diff`: applies the safe fixes of the linter.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::MaxInputBytes;
use fast_yaml_linter::config::CanonicalPath;
use fast_yaml_linter::{DiagnosticCode, FixOutcome, Linter, fix_source};
use fast_yaml_parallel::{
    AtomicWriteError, Error as ParallelError, FileId, InPlaceTarget, RewriteError, SymlinkPolicy,
    SymlinkRefused, read_file, shared_pool,
};
use rayon::ThreadPool;
use rayon::prelude::*;

use crate::commands::diff::write_unified;
use crate::commands::lint::LintCommand;
use crate::commands::ordered::{NodeShare, run_ordered};
use crate::discovery::{BatchSource, DiscoveryOrigin, FileDiscovery, InputPath};
use crate::error::{self, ExitCode};
use crate::invocation::{BatchTarget, Target};
use crate::io::InputSource;
use crate::io::in_place::{HARD_LINK_HINT, hard_link_policy};

/// A file to fix, and how it was named.
struct FixFile {
    path: PathBuf,
    origin: DiscoveryOrigin,
}

/// The files a batch lints.
fn batch_files(target: &BatchTarget, source: &BatchSource) -> Result<Vec<FixFile>> {
    let discovery = FileDiscovery::new(target.discovery.clone())
        .context("Failed to initialize file discovery")?;
    let files = discovery
        .discover_source(source)
        .context("Failed to discover files")?;
    let mut files: Vec<FixFile> = files
        .into_iter()
        .map(|file| FixFile {
            path: file.path,
            origin: file.origin,
        })
        .collect();
    // The lint run that follows lists files in path order
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Takes the symlinks the user named out of `source`: discovery would resolve them, and
/// `--fix` must not write through a link.
fn without_symlinks(source: &BatchSource) -> (Vec<PathBuf>, Option<BatchSource>) {
    let mut links = Vec::new();
    let rest = match source {
        BatchSource::Paths(paths) => {
            let rest: Vec<InputPath> = paths
                .iter()
                .filter(|path| match path {
                    InputPath::File(path) if path.is_symlink() => {
                        links.push(path.clone());
                        false
                    }
                    _ => true,
                })
                .cloned()
                .collect();
            (!rest.is_empty()).then_some(BatchSource::Paths(rest))
        }
        BatchSource::Listed(list) => {
            let rest: Vec<&str> = list
                .lines()
                .filter(|line| {
                    let path = Path::new(line.trim());
                    let link = !line.trim_start().starts_with('#') && path.is_symlink();
                    if link {
                        links.push(path.to_owned());
                    }
                    !link
                })
                .collect();
            Some(BatchSource::Listed(rest.join("\n")))
        }
        BatchSource::StdinList => Some(BatchSource::StdinList),
    };
    (links, rest)
}

fn warn_refused(path: &Path, rules: &[DiagnosticCode]) {
    for rule in rules {
        error::stderr_line(format_args!(
            "warning: '{}': fix rejected for {}",
            DisplayPath::new(path),
            rule.as_str()
        ));
    }
}

fn warn_incomplete(path: &Path) {
    error::stderr_line(format_args!(
        "warning: '{}': safe fixes remain; run --fix again",
        DisplayPath::new(path)
    ));
}

fn canonical_of(file: &FixFile) -> Option<CanonicalPath> {
    CanonicalPath::new(&file.path).ok()
}

/// Where a file of a batch is worked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Parallel,
    /// By the consumer, in file order: the file is too large, shares its inode with another
    /// name of the batch, or cannot be told apart from others.
    Serial,
}

/// A file a worker leaves to the consumer, which works on it when its turn comes.
struct Deferred;

/// Admits a file of any size: nothing is deferred.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature of an admission check; `Infallible` proves it never defers"
)]
const fn any_size(_len: usize) -> Result<(), Infallible> {
    Ok(())
}

/// Admits a file that fits a worker's `share` of the lint budget.
fn within(share: NodeShare) -> impl Fn(usize) -> Result<(), Deferred> {
    move |len| {
        if share.is_heavy(len) {
            Err(Deferred)
        } else {
            Ok(())
        }
    }
}

/// The outcome of `--fix` on one file.
enum FileFix {
    Failed(ParallelError),
    Done {
        refused: Vec<DiagnosticCode>,
        incomplete: bool,
    },
}

/// The outcome of `--diff` on one input.
enum Preview {
    Unchanged,
    Rejected(Vec<DiagnosticCode>),
    Fixed {
        refused: Vec<DiagnosticCode>,
        incomplete: bool,
        diff: Vec<u8>,
    },
}

fn route_all(pool: &ThreadPool, files: &[FixFile], share: NodeShare) -> Vec<Route> {
    let stats: Vec<Option<(u64, Option<FileId>)>> = pool.install(|| {
        files
            .par_iter()
            .map(|file| {
                let len = std::fs::metadata(&file.path).ok()?.len();
                Some((len, FileId::of_path(&file.path).ok()?))
            })
            .collect()
    });
    let mut names: HashMap<FileId, usize> = HashMap::new();
    for id in stats.iter().flatten().filter_map(|(_, id)| *id) {
        *names.entry(id).or_insert(0) += 1;
    }
    stats
        .into_iter()
        .map(|stat| match stat {
            Some((len, Some(id)))
                if names.get(&id) == Some(&1)
                    && !share.is_heavy(usize::try_from(len).unwrap_or(usize::MAX)) =>
            {
                Route::Parallel
            }
            _ => Route::Serial,
        })
        .collect()
}

/// Works on every file of a batch and hands the outcomes to `consume` in file order.
///
/// `bounded` runs on the workers with the share of the lint budget it must stay within, and
/// defers a file that does not; the consumer then runs `alone` on it, one file at a time.
fn in_file_order<T: Send>(
    cmd: &LintCommand,
    batch: &BatchTarget,
    files: &[FixFile],
    bounded: impl Fn(&FixFile, NodeShare) -> Result<T, Deferred> + Sync,
    alone: impl Fn(&FixFile) -> T,
    mut consume: impl FnMut(&FixFile, T) -> Result<()>,
) -> Result<()> {
    let workers = batch.workers.threads();
    let pool = shared_pool(workers).context("Failed to build thread pool")?;
    let share = NodeShare::of(cmd.lint_config.max_nodes, workers);
    let routes = route_all(&pool, files, share);
    let job = |index: usize| match routes[index] {
        Route::Parallel => bounded(&files[index], share),
        Route::Serial => Err(Deferred),
    };
    // A payload may be a whole diff, so the window is narrow
    let window = workers.get().saturating_mul(2);
    run_ordered(&pool, files.len(), window, &job, |results| {
        for (file, prepared) in files.iter().zip(results) {
            consume(file, prepared.unwrap_or_else(|Deferred| alone(file)))?;
        }
        Ok(())
    })
}

/// Rewrites one file with its fixes, unless `admit` refuses its size.
///
/// A file that cannot be linted is left to the lint run that follows, which reports why.
fn fix_file<D>(
    linter: &Linter,
    max: MaxInputBytes,
    file: &FixFile,
    admit: impl Fn(usize) -> Result<(), D>,
) -> Result<FileFix, D> {
    let canonical = canonical_of(file);
    let target = InPlaceTarget::new(file.path.clone(), hard_link_policy(file.origin))
        .with_symlinks(SymlinkPolicy::Refuse);
    let mut refused = Vec::new();
    let mut incomplete = false;
    let mut deferred = None;
    let written = target.rewrite(max, |text| {
        // The file may have grown after it was routed
        if let Err(too_large) = admit(text.len()) {
            deferred = Some(too_large);
            return Ok(None);
        }
        fix_source(linter, text, canonical.as_ref()).map(|outcome| match outcome {
            FixOutcome::Fixed(fixed) => {
                refused = fixed.rejected_rules;
                incomplete = fixed.incomplete;
                Some(fixed.text)
            }
            FixOutcome::Rejected { rejected_rules } => {
                refused = rejected_rules;
                None
            }
            FixOutcome::Unchanged => None,
        })
    });
    if let Some(too_large) = deferred {
        return Err(too_large);
    }
    Ok(match written {
        Ok(_) | Err(RewriteError::Transform(_)) => FileFix::Done {
            refused,
            incomplete,
        },
        // The lint run that follows reports a file it cannot read, with its path
        Err(RewriteError::File(error)) if is_unreadable(&error) => FileFix::Done {
            refused,
            incomplete,
        },
        Err(RewriteError::File(error)) => FileFix::Failed(error),
    })
}

/// Whether a file failed to decode or exceeded `max_input_bytes`, which the same limit makes the
/// lint run report as well.
const fn is_unreadable(error: &ParallelError) -> bool {
    matches!(
        error,
        ParallelError::Decode { .. } | ParallelError::InputTooLarge(_)
    )
}

/// Prints the warnings of a fixed file, or its error, and returns whether it was written.
fn report_fix(file: &FixFile, outcome: FileFix) -> bool {
    match outcome {
        FileFix::Failed(error) => {
            error::stderr_line(format_args!(
                "error: {}",
                failure_message(&file.path, &error)
            ));
            false
        }
        FileFix::Done {
            refused,
            incomplete,
        } => {
            warn_refused(&file.path, &refused);
            if incomplete {
                warn_incomplete(&file.path);
            }
            true
        }
    }
}

/// The message of a failed file: `Io` and `Write` name the path themselves, the rest do not.
fn failure_message(path: &Path, error: &ParallelError) -> String {
    let source = match error {
        ParallelError::Write { source, .. } | ParallelError::Io { source, .. } => source.get_ref(),
        _ => None,
    };
    let hint = if source.is_some_and(|e| {
        matches!(
            e.downcast_ref::<AtomicWriteError>(),
            Some(AtomicWriteError::HardLinkRefused(_))
        )
    }) {
        format!("; {HARD_LINK_HINT}")
    } else {
        String::new()
    };
    if source.is_some_and(<dyn std::error::Error + Send + Sync>::is::<SymlinkRefused>) {
        return format!("'{}': {SymlinkRefused}", DisplayPath::new(path));
    }
    match error {
        ParallelError::Io { .. } | ParallelError::Write { .. } => format!("{error}{hint}"),
        _ => format!("'{}': {error}{hint}", DisplayPath::new(path)),
    }
}

/// Fixes the files of `target`, which is not stdin.
///
/// Returns whether every file that needed writing was written.
///
/// # Errors
///
/// Returns an error if the files cannot be discovered.
pub fn apply(cmd: &LintCommand, target: &Target) -> Result<bool> {
    let linter = Linter::with_config(cmd.lint_config.clone());
    let max = cmd.lint_config.max_input_bytes;
    let mut failed = false;
    let files = match target {
        Target::Stdin => Vec::new(),
        Target::File(path) if cmd.is_ignored(path) => Vec::new(),
        Target::File(path) => vec![FixFile {
            path: path.clone(),
            origin: DiscoveryOrigin::DirectPath,
        }],
        Target::Batch(batch) => {
            let (links, source) = without_symlinks(&batch.source);
            for path in links {
                error::stderr_line(format_args!(
                    "error: '{}': {SymlinkRefused}",
                    DisplayPath::new(&path)
                ));
                failed = true;
            }
            match source {
                Some(source) => batch_files(batch, &source)?,
                None => Vec::new(),
            }
        }
    };
    // Before anything is rewritten: the report that follows would refuse only afterwards
    cmd.output
        .ensure_not_inputs(files.iter().map(|file| file.path.as_path()))?;
    let alone = |file: &FixFile| {
        let Ok(outcome) = fix_file(&linter, max, file, any_size);
        outcome
    };
    let mut report = |file: &FixFile, outcome| {
        failed |= !report_fix(file, outcome);
        Ok(())
    };
    match target {
        Target::Batch(batch) => {
            let bounded = |file: &FixFile, share| fix_file(&linter, max, file, within(share));
            in_file_order(cmd, batch, &files, bounded, alone, report)?;
        }
        Target::Stdin | Target::File(_) => {
            for file in &files {
                report(file, alone(file))?;
            }
        }
    }
    Ok(!failed)
}

/// Computes what `--fix` would change in `text`.
fn preview_text(
    linter: &Linter,
    label: &Path,
    text: &str,
    canonical: Option<&CanonicalPath>,
) -> Result<Preview> {
    let outcome = fix_source(linter, text, canonical)
        .with_context(|| format!("failed to lint '{}'", DisplayPath::new(label)))?;
    Ok(match outcome {
        FixOutcome::Fixed(fixed) => {
            let mut diff = Vec::new();
            write_unified(
                &mut diff,
                &DisplayPath::new(label).to_string(),
                text,
                &fixed.text,
                &fixed.changes,
            )
            .context("Failed to write the diff")?;
            Preview::Fixed {
                refused: fixed.rejected_rules,
                incomplete: fixed.incomplete,
                diff,
            }
        }
        FixOutcome::Rejected { rejected_rules } => Preview::Rejected(rejected_rules),
        FixOutcome::Unchanged => Preview::Unchanged,
    })
}

/// Why a file of a batch could not be previewed.
enum PreviewError {
    Read(ParallelError),
    Lint(anyhow::Error),
}

/// Previews one file of a batch, unless `admit` refuses its size.
fn preview_file<D>(
    linter: &Linter,
    max: MaxInputBytes,
    file: &FixFile,
    admit: impl Fn(usize) -> Result<(), D>,
) -> Result<Result<Preview, PreviewError>, D> {
    let text = match read_file(&file.path, max) {
        Ok(text) => text,
        Err(error) => return Ok(Err(PreviewError::Read(error))),
    };
    admit(text.len())?;
    Ok(
        preview_text(linter, &file.path, &text, canonical_of(file).as_ref())
            .map_err(PreviewError::Lint),
    )
}

/// Prints the warnings and the diff of a previewed input, and returns whether it would change.
fn emit_preview(label: &Path, preview: Preview, out: &mut impl Write) -> Result<bool> {
    match preview {
        Preview::Unchanged => Ok(false),
        Preview::Rejected(rules) => {
            warn_refused(label, &rules);
            Ok(false)
        }
        Preview::Fixed {
            refused,
            incomplete,
            diff,
        } => {
            warn_refused(label, &refused);
            if incomplete {
                warn_incomplete(label);
            }
            out.write_all(&diff).context("Failed to write the diff")?;
            Ok(true)
        }
    }
}

/// Prints the diff of what `--fix` would change, without writing.
///
/// # Errors
///
/// Returns an error if an input cannot be read or linted, or the output cannot be written.
pub fn preview(cmd: &LintCommand, target: &Target) -> Result<ExitCode> {
    let linter = Linter::with_config(cmd.lint_config.clone());
    // Symlinks are refused as `--fix` refuses them, so that both report the same changes
    let mut links = Vec::new();
    let files = match target {
        Target::Batch(batch) => {
            let (named, source) = without_symlinks(&batch.source);
            links = named;
            match source {
                Some(source) => batch_files(batch, &source)?,
                None => Vec::new(),
            }
        }
        Target::File(path) if path.is_symlink() && !cmd.is_ignored(path) => {
            links.push(path.clone());
            Vec::new()
        }
        Target::Stdin | Target::File(_) => Vec::new(),
    };
    match target {
        Target::File(path) => cmd.output.ensure_not_input(path)?,
        Target::Stdin | Target::Batch(_) => cmd
            .output
            .ensure_not_inputs(files.iter().map(|file| file.path.as_path()))?,
    }
    let mut sink = cmd.output.sink()?;
    let mut out = BufWriter::new(&mut sink);
    let mut changed = false;
    for path in &links {
        error::stderr_line(format_args!(
            "error: '{}': {SymlinkRefused}",
            DisplayPath::new(path)
        ));
    }
    let mut failed = !links.is_empty();
    let max = cmd.lint_config.max_input_bytes;
    let mut print_one = |label: &Path, preview: Preview| {
        changed |= emit_preview(label, preview, &mut out)?;
        anyhow::Ok(())
    };
    match target {
        Target::Stdin => {
            let input = InputSource::from_stdin(max)?;
            let label = Path::new("<stdin>");
            print_one(label, preview_text(&linter, label, input.as_str(), None)?)?;
        }
        Target::File(path) if cmd.is_ignored(path) || path.is_symlink() => {}
        Target::File(path) => {
            let input = InputSource::from_file(path, max)?;
            let canonical = CanonicalPath::new(path).ok();
            let preview = preview_text(&linter, path, input.as_str(), canonical.as_ref())?;
            print_one(path, preview)?;
        }
        Target::Batch(batch) => {
            let bounded = |file: &FixFile, share| preview_file(&linter, max, file, within(share));
            let alone = |file: &FixFile| {
                let Ok(previewed) = preview_file(&linter, max, file, any_size);
                previewed
            };
            let consume = |file: &FixFile, previewed: Result<Preview, PreviewError>| {
                match previewed {
                    Ok(preview) => print_one(&file.path, preview)?,
                    // The other files still get their diff
                    Err(PreviewError::Read(error)) => {
                        error::stderr_line(format_args!(
                            "error: {}",
                            failure_message(&file.path, &error)
                        ));
                        failed = true;
                    }
                    Err(PreviewError::Lint(err)) => {
                        error::stderr_line(format_args!("error: {err:#}"));
                        failed = true;
                    }
                }
                Ok(())
            };
            in_file_order(cmd, batch, &files, bounded, alone, consume)?;
        }
    }
    out.flush().context("Failed to write the diff")?;
    drop(out);
    sink.finish()?;
    Ok(if changed || failed {
        ExitCode::Failure
    } else {
        ExitCode::Success
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use fast_yaml_linter::config::MaxLintNodes;
    use fast_yaml_parallel::WorkerCount;

    use super::*;

    #[test]
    fn only_a_small_file_of_one_name_goes_to_a_worker() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<FixFile> = ["small", "heavy", "linked", "link", "missing"]
            .iter()
            .map(|name| FixFile {
                path: dir.path().join(name),
                origin: DiscoveryOrigin::DirectPath,
            })
            .collect();
        std::fs::write(&files[0].path, "a: 1\n").unwrap();
        std::fs::write(&files[1].path, "a: 1\n".repeat(100)).unwrap();
        std::fs::write(&files[2].path, "a: 1\n").unwrap();
        std::fs::hard_link(&files[2].path, &files[3].path).unwrap();
        let workers = WorkerCount::new(2).unwrap();
        let share = NodeShare::of(MaxLintNodes::new(NonZeroUsize::new(200).unwrap()), workers);
        let pool = shared_pool(workers).unwrap();

        assert_eq!(
            route_all(&pool, &files, share),
            [
                Route::Parallel,
                Route::Serial,
                Route::Serial,
                Route::Serial,
                Route::Serial,
            ]
        );
    }
}
