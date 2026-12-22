//! Batch format command execution.

use std::path::PathBuf;

use fast_yaml_parallel::{
    CommentPolicy, Error as ParallelError, FileProcessor, InPlaceTarget, ScanAheadPolicy,
};

use crate::commands::format::error_message;
use crate::config::{CommonConfig, FormatterConfig, ParallelConfig};
use crate::discovery::FileDiscovery;
use crate::error::{Doing, ExitCode, RaiseHint, Result, WhileDoing as _, names_its_path};
use crate::invocation::BatchTarget;
use crate::io::in_place::{HARD_LINK_HINT, WriteAdvice, hard_link_policy, write_advice};
use crate::io::input::InputOrigin;
use crate::reporter::{BatchStats, ReportEvent, Reporter};
use fast_yaml_core::limits::MaxInputBytes;

/// What a batch format run does with the formatted files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchWrite {
    /// Rewrite files that change
    InPlace,
    /// Report what would change without writing
    DryRun,
}

fn batch_error_message(error: &ParallelError) -> String {
    let mut message = error_message(error);
    if write_advice(error) == Some(WriteAdvice::HardLink) {
        message = format!("{message}; {HARD_LINK_HINT}");
    }
    if let Some(hint) = RaiseHint::of_parallel(error) {
        message = format!("{message} ({hint})");
    }
    message
}

/// Execute batch formatting on multiple files.
pub fn execute_batch(
    common: &CommonConfig,
    format_config: &FormatterConfig,
    target: &BatchTarget,
    write: BatchWrite,
    comments: CommentPolicy,
    max_input: MaxInputBytes,
    scan_ahead: ScanAheadPolicy,
) -> Result<ExitCode> {
    let discovery = FileDiscovery::new(target.discovery.clone()).doing(|| Doing::InitDiscovery)?;

    let files = discovery
        .discover_source(&target.source)
        .doing(|| Doing::DiscoverFiles)?;
    tracing::debug!(
        files = files.len(),
        workers = target.workers.threads().get(),
        "discovered files for a format batch"
    );

    // Only an empty --stdin-files list gets here
    if files.is_empty() {
        return Ok(ExitCode::Success);
    }

    // Create reporter
    let reporter = Reporter::new(common.output.clone());

    let file_paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();

    let emitter_config = format_config
        .with_file_style(&InputOrigin::Stdin, common.output.is_verbose())?
        .to_emitter_config();

    let processor = FileProcessor::with_config(
        ParallelConfig::new()
            .with_workers(target.workers)
            .with_max_input_bytes(max_input)
            .with_scan_ahead_policy(scan_ahead)
            .with_markdown(target.discovery.markdown),
    );

    let result = match write {
        BatchWrite::DryRun => processor.check_format(&file_paths, &emitter_config, comments),
        BatchWrite::InPlace => {
            let targets: Vec<InPlaceTarget> = files
                .iter()
                .map(|file| InPlaceTarget::new(file.path.clone(), hard_link_policy(file.origin)))
                .collect();
            processor.format_in_place(&targets, &emitter_config, comments)
        }
    };

    // In dry-run mode, 'changed' means "would change"; in in-place mode it means "formatted".
    let (would_change, formatted) = match write {
        BatchWrite::DryRun => (result.changed(), 0),
        BatchWrite::InPlace => (0, result.changed()),
    };

    reporter.report(ReportEvent::BatchSummary(BatchStats {
        total: result.total(),
        formatted,
        unchanged: result.unchanged(),
        would_change,
        failed: result.failed(),
        duration: result.duration(),
    }))?;

    // Report errors
    for (path, error) in result.errors() {
        reporter.report(ReportEvent::Error {
            path: (!names_its_path(error)).then_some(path),
            message: &batch_error_message(error),
        })?;
    }

    // Return appropriate exit code
    Ok(if result.failed() > 0 {
        ExitCode::Failure
    } else if would_change > 0 {
        ExitCode::WouldChange
    } else {
        ExitCode::Success
    })
}
