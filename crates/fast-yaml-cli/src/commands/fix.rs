//! `fy lint --fix` and `--diff`: applies the safe fixes of the linter.

use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_linter::config::CanonicalPath;
use fast_yaml_linter::{DiagnosticCode, FixOutcome, Linter, fix_source};
use fast_yaml_parallel::{
    AtomicWriteError, Error as ParallelError, InPlaceTarget, RewriteError, SymlinkPolicy,
    SymlinkRefused, read_file,
};

use crate::commands::diff::write_unified;
use crate::commands::lint::LintCommand;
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
    Ok(files
        .into_iter()
        .map(|file| FixFile {
            path: file.path,
            origin: file.origin,
        })
        .collect())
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

/// Rewrites one file with its fixes.
///
/// A file that cannot be linted is left to the lint run that follows, which reports why.
fn fix_file(cmd: &LintCommand, linter: &Linter, file: &FixFile) -> Result<(), String> {
    let canonical = canonical_of(file);
    let target = InPlaceTarget::new(file.path.clone(), hard_link_policy(file.origin))
        .with_symlinks(SymlinkPolicy::Refuse);
    let mut refused = Vec::new();
    let mut incomplete = false;
    let written = target.rewrite(cmd.lint_config.max_input_bytes, |text| {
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
    match written {
        Ok(_) | Err(RewriteError::Transform(_)) => {}
        Err(RewriteError::File(error)) => return Err(write_message(&file.path, &error)),
    }
    warn_refused(&file.path, &refused);
    if incomplete {
        warn_incomplete(&file.path);
    }
    Ok(())
}

fn write_message(path: &Path, error: &ParallelError) -> String {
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
    format!("{error}{hint}")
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
    let mut failed = false;
    let mut report = |message: String| {
        error::stderr_line(format_args!("error: {message}"));
        failed = true;
    };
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
                report(format!("'{}': {SymlinkRefused}", DisplayPath::new(&path)));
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
    for file in &files {
        if let Err(message) = fix_file(cmd, &linter, file) {
            report(message);
        }
    }
    Ok(!failed)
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
    let mut preview_one = |label: &Path, text: &str, canonical: Option<&CanonicalPath>| {
        match fix_source(&linter, text, canonical)
            .with_context(|| format!("failed to lint '{}'", DisplayPath::new(label)))?
        {
            FixOutcome::Fixed(fixed) => {
                changed = true;
                warn_refused(label, &fixed.rejected_rules);
                if fixed.incomplete {
                    warn_incomplete(label);
                }
                write_unified(
                    &mut out,
                    &DisplayPath::new(label).to_string(),
                    text,
                    &fixed.text,
                    &fixed.changes,
                )
                .context("Failed to write the diff")?;
            }
            FixOutcome::Rejected { rejected_rules } => warn_refused(label, &rejected_rules),
            FixOutcome::Unchanged => {}
        }
        anyhow::Ok(())
    };
    let max = cmd.lint_config.max_input_bytes;
    match target {
        Target::Stdin => {
            let input = InputSource::from_stdin(max)?;
            preview_one(Path::new("<stdin>"), input.as_str(), None)?;
        }
        Target::File(path) if cmd.is_ignored(path) || path.is_symlink() => {}
        Target::File(path) => {
            let input = InputSource::from_file(path, max)?;
            let canonical = CanonicalPath::new(path).ok();
            preview_one(path, input.as_str(), canonical.as_ref())?;
        }
        Target::Batch(_) => {
            for file in &files {
                let previewed = read_file(&file.path, max)
                    .map_err(anyhow::Error::from)
                    .and_then(|text| preview_one(&file.path, &text, canonical_of(file).as_ref()));
                // The other files still get their diff
                if let Err(err) = previewed {
                    error::stderr_line(format_args!("error: {err:#}"));
                    failed = true;
                }
            }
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
