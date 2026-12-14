//! fast-yaml-parallel: Multi-threaded YAML processing.
//!
//! Provides parallel processing for:
//! - Multi-document YAML streams (document-level parallelism)
//! - Multiple YAML files (file-level parallelism)
//!
//! # Performance
//!
//! Expected speedup on multi-document files:
//! - 4 cores: 3-3.5x faster
//! - 8 cores: 6-6.5x faster
//! - 16 cores: 10-12x faster
//!
//! # When to Use
//!
//! Use parallel processing when:
//! - Processing multi-document YAML streams (logs, configs, data dumps)
//! - Batch processing multiple YAML files
//! - Input size > 1MB with multiple documents
//! - Running on multi-core hardware (4+ cores recommended)
//!
//! Use sequential processing when:
//! - Single document files
//! - Small files (<100KB)
//! - Memory constrained environments
//!
//! # Examples
//!
//! Document-level parallelism:
//!
//! ```
//! use fast_yaml_parallel::parse_parallel;
//!
//! let yaml = "---\nfoo: 1\n---\nbar: 2\n---\nbaz: 3";
//! let docs = parse_parallel(yaml)?;
//! assert_eq!(docs.len(), 3);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! File-level parallelism:
//!
//! ```no_run
//! use fast_yaml_parallel::{FileProcessor, Config};
//! use std::path::PathBuf;
//!
//! let processor = FileProcessor::new();
//! let paths = vec![PathBuf::from("file1.yaml"), PathBuf::from("file2.yaml")];
//! let result = processor.parse_files(&paths);
//!
//! println!("Processed {} files, {} successful, {} failed",
//!          result.total(), result.succeeded(), result.failed());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Custom configuration:
//!
//! ```
//! use fast_yaml_parallel::{parse_parallel_with_config, Config, WorkerCount, Workers};
//!
//! let config = Config::new()
//!     .with_workers(Workers::Fixed(WorkerCount::new(8)?))
//!     .with_sequential_threshold(2048);
//!
//! let yaml = "---\nfoo: 1\n---\nbar: 2";
//! let docs = parse_parallel_with_config(yaml, &config)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]
#![warn(missing_docs)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod atomic;
mod chunker;
mod config;
mod error;
mod processor;

// New modules
mod files;
mod io;
#[cfg(feature = "markdown")]
#[cfg_attr(docsrs, doc(cfg(feature = "markdown")))]
pub mod markdown;
mod pool;
mod result;
mod scan_ahead;
mod trace;
mod workers;

// Core public API
pub use atomic::{
    AtomicFile, AtomicWriteError, FileId, HardLinkPolicy, HardLinkRefused, SymlinkPolicy,
    SymlinkRefused, TargetChanged, write_atomic, write_atomic_bound,
};
pub use config::{Config, MIN_PARALLEL_ITEMS};
pub use error::{Error, ErrorKind, Result};
pub use fast_yaml_core::Value;
pub use fast_yaml_core::events::EventTape;
pub use fast_yaml_core::limits::{MaxDocuments, MaxInputBytes};
pub use processor::ParallelPlan;

// File-level parallelism
pub use files::{
    BaseDir, BaseDirError, BaseDirRefused, CommentPolicy, FileProcessor, FormatOutput,
    InPlaceTarget, Rewrite, RewriteError,
};
pub use io::{read_file, read_file_identified};
pub use pool::shared_pool;
pub use result::{BatchResult, FileOutcome, FileResult};
pub use scan_ahead::{ScanAheadLane, ScanAheadPolicy};
pub use workers::{WorkerCount, Workers};

/// Parse multi-document YAML stream in parallel.
///
/// Automatically detects document boundaries and distributes
/// parsing across multiple threads. Falls back to sequential
/// parsing for single-document inputs.
///
/// # Errors
///
/// Returns `Error::Parse` if any document fails to parse.
/// The error includes the document index for debugging.
///
/// Returns `Error::InputTooLarge` if the input exceeds [`Config::max_input_bytes`] (default
/// 100 MiB) and `Error::Parse` with `LimitKind::Documents` if it holds more documents than
/// `ParseLimits::max_documents` (default 100 000); the latter is checked before any document
/// is parsed.
///
/// # Known differences
///
/// A column-0 `---` inside a top-level literal or folded block scalar is content for both this
/// function and `saphyr` (`Parser::parse_all`) when the header has no indentation indicator
/// and the first content line starts at column 0 (`--- |\nx\n---\nb: 1\n` is one document).
/// With an indented body the marker ends the document; `--- |2\n---\nb: 1\n`, an empty scalar
/// with an explicit indent indicator, is an error in both. A
/// column-0 `...` ends the scalar in both.
///
/// An unclosed quoted scalar or flow collection cut by `---` is an error in both; the
/// message and position may differ.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::parse_parallel;
///
/// let yaml = "---\nfoo: 1\n---\nbar: 2";
/// let docs = parse_parallel(yaml)?;
/// assert_eq!(docs.len(), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn parse_parallel(input: &str) -> Result<Vec<Value>> {
    let config = Config::default();
    processor::process_parallel(input, &config)
}

/// Parse multi-document YAML with custom configuration.
///
/// Allows fine-tuning of parallelism parameters for specific
/// workloads and hardware configurations.
///
/// # Errors
///
/// Returns `Error` if parsing or configuration fails.
///
/// # Known differences
///
/// Same as [`parse_parallel`]: a column-0 `---` inside a top-level block scalar splits the
/// document here but is scalar content for `Parser::parse_all`.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::{parse_parallel_with_config, Config, WorkerCount, Workers};
///
/// let config = Config::new()
///     .with_workers(Workers::Fixed(WorkerCount::new(4)?));
///
/// let yaml = "---\nfoo: 1\n---\nbar: 2";
/// let docs = parse_parallel_with_config(yaml, &config)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn parse_parallel_with_config(input: &str, config: &Config) -> Result<Vec<Value>> {
    processor::process_parallel(input, config)
}

/// Records the parser events of multi-document YAML in parallel, for a binding that builds its own
/// values on the calling thread.
///
/// Replay the tapes with a [`TapeReader`](fast_yaml_core::events::TapeReader) and
/// [`load_documents`](fast_yaml_core::host_load::load_documents). Replay raises the error a
/// sequential load raises, at the same position: a stream that fails in any chunk is recorded
/// again in one piece. Recursive aliases are recorded, not rejected.
///
/// # Errors
///
/// Returns error if the input size or the document count exceeds its limit, the input holds a
/// character YAML does not allow, or the thread pool cannot be built. Parse errors are kept in
/// the tapes.
///
/// # Examples
///
/// ```
/// use fast_yaml_core::events::{Event, TapeReader};
/// use fast_yaml_parallel::{Config, parse_parallel_tapes};
///
/// let tapes = parse_parallel_tapes("---\nfoo: 1\n---\nbar: 2", &Config::default())?;
/// let documents = TapeReader::new(tapes)
///     .filter(|item| matches!(item, Ok(item) if matches!(item.event, Event::DocumentStart { .. })))
///     .count();
/// assert_eq!(documents, 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn parse_parallel_tapes(input: &str, config: &Config) -> Result<Vec<EventTape>> {
    processor::record_parallel(input, config)
}

/// Like [`parse_parallel_tapes`] for a host that can load text itself: when nothing would run in
/// parallel it records no events and answers [`ParallelPlan::Direct`].
///
/// # Errors
///
/// Like [`parse_parallel_tapes`].
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::{Config, ParallelPlan, plan_parallel_load};
///
/// let plan = plan_parallel_load("foo: 1", &Config::default())?;
/// assert!(matches!(plan, ParallelPlan::Direct));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn plan_parallel_load(input: &str, config: &Config) -> Result<ParallelPlan> {
    processor::plan_parallel(input, config)
}

/// Process multiple YAML files in parallel.
///
/// Convenience function for batch file processing with default config.
///
/// # Examples
///
/// ```no_run
/// use fast_yaml_parallel::process_files;
/// use std::path::PathBuf;
///
/// let paths = vec![PathBuf::from("file1.yaml"), PathBuf::from("file2.yaml")];
/// let result = process_files(&paths);
///
/// println!("Processed {} files", result.total());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn process_files(paths: &[std::path::PathBuf]) -> BatchResult {
    FileProcessor::new().parse_files(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_parallel_basic() {
        let yaml = "---\nfoo: 1\n---\nbar: 2";
        let docs = parse_parallel(yaml).unwrap();
        assert_eq!(docs.len(), 2);
    }

    #[test]
    fn test_parse_parallel_single_document() {
        let yaml = "foo: 1\nbar: 2";
        let docs = parse_parallel(yaml).unwrap();
        assert_eq!(docs.len(), 1);
    }

    #[test]
    fn test_parse_parallel_error() {
        let yaml = "---\nvalid: true\n---\ninvalid: [";
        let result = parse_parallel(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_parallel_with_config() {
        let config = Config::new().with_workers(Workers::try_from(2).unwrap());
        let yaml = "---\nfoo: 1\n---\nbar: 2";
        let docs = parse_parallel_with_config(yaml, &config).unwrap();
        assert_eq!(docs.len(), 2);
    }

    #[test]
    fn test_parse_parallel_empty_input() {
        let yaml = "";
        let docs = parse_parallel(yaml).unwrap();
        assert_eq!(docs.len(), 0);
    }

    #[test]
    fn test_parse_parallel_many_documents() {
        use std::fmt::Write;
        let mut yaml = String::new();
        for i in 0..100 {
            yaml.push_str("---\n");
            let _ = writeln!(yaml, "id: {i}");
        }

        let docs = parse_parallel(&yaml).unwrap();
        assert_eq!(docs.len(), 100);
    }

    #[test]
    fn test_process_files_empty() {
        let result = process_files(&[]);
        assert_eq!(result.total(), 0);
        assert!(result.is_success());
    }
}
