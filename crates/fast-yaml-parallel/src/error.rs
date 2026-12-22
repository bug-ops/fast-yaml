//! Error types for parallel processing operations.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fast_yaml_core::DecodeError;
use fast_yaml_core::ParseError as CoreParseError;
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::InputTooLarge;
use thiserror::Error;

use crate::atomic::{AtomicWriteError, HardLinkRefused, SymlinkRefused};

/// Unified error type for all parallel operations.
///
/// The `Markdown` variant exists only with the `markdown` feature. Cargo unifies features, so
/// enable it yourself to `match` exhaustively in every build.
#[derive(Error, Debug)]
pub enum Error {
    /// Failed to parse a document; the source error names the document when it is not the first.
    #[error("failed to parse YAML: {source}")]
    Parse {
        /// Zero-based index of the document that failed.
        index: usize,

        /// The underlying parse error from fast-yaml-core.
        #[source]
        source: CoreParseError,
    },

    /// File I/O error.
    #[error("failed to read '{}': {source}", DisplayPath::new(.path))]
    Io {
        /// Path to the file that failed.
        path: PathBuf,

        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// File content is not UTF-8 text (unsupported encoding or invalid bytes).
    #[error("{source}")]
    Decode {
        /// Path to the file that failed.
        path: PathBuf,

        /// The underlying decode error from fast-yaml-core.
        #[source]
        source: DecodeError,
    },

    /// Failed to format a file.
    ///
    /// The message includes the source error because bindings surface only `Display`.
    #[error("failed to format '{}': {source}", DisplayPath::new(.path))]
    Format {
        /// Path to the file that failed.
        path: PathBuf,

        /// The underlying emission error.
        #[source]
        source: fast_yaml_core::EmitError,
    },

    /// Failed to format a YAML block of a Markdown file.
    #[cfg(feature = "markdown")]
    #[error("failed to format '{}': {source}", DisplayPath::new(.path))]
    Markdown {
        /// Path to the Markdown file.
        path: PathBuf,

        /// Which block failed and why.
        #[source]
        source: crate::markdown::MarkdownError<fast_yaml_core::EmitError>,
    },

    /// A file contains no YAML document.
    #[error("empty document in '{}'", DisplayPath::new(.path))]
    EmptyDocument {
        /// Path to the empty file.
        path: PathBuf,
    },

    /// Failed to write file.
    #[error("failed to write '{}': {source}", DisplayPath::new(.path))]
    Write {
        /// Path to the file that failed.
        path: PathBuf,

        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The file to read is a symbolic link and links are refused.
    #[error("failed to read '{}': {SymlinkRefused}", DisplayPath::new(.path))]
    ReadSymlinkRefused {
        /// Path to the refused link.
        path: PathBuf,
    },

    /// The file to write is a symbolic link and links are refused.
    #[error("failed to write '{}': {SymlinkRefused}", DisplayPath::new(.path))]
    WriteSymlinkRefused {
        /// Path to the refused link.
        path: PathBuf,
    },

    /// The file to write has other hard links and writing through them is refused.
    #[error("failed to write '{}': {source}", DisplayPath::new(.path))]
    HardLinkRefused {
        /// Path to the refused file.
        path: PathBuf,

        /// How many links the file has.
        #[source]
        source: HardLinkRefused,
    },

    /// Input larger than the configured maximum (`DoS` protection).
    #[error(transparent)]
    InputTooLarge(#[from] InputTooLarge),

    /// Building the Rayon thread pool failed.
    #[error("failed to build thread pool")]
    ThreadPool(#[source] Arc<rayon::ThreadPoolBuildError>),
}

/// Coarse class of an [`enum@Error`], for bindings that report a failure as a kind plus a message.
///
/// Classified by the underlying cause, so a resource limit hit while scanning for comments is
/// still [`Limit`](Self::Limit).
///
/// The enum is exhaustive on purpose: bindings map every kind to their own type, so adding one
/// is a deliberate, compiler-checked change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// Reading the file failed, including a path that is not a regular file.
    Io,
    /// The file is not UTF-8 text.
    Decode,
    /// The text is not valid YAML.
    Parse,
    /// A resource limit was exceeded: input size, depth, aliases, scan-ahead or documents.
    Limit,
    /// Emitting the formatted document failed.
    Format,
    /// The file holds no YAML document.
    EmptyDocument,
    /// A comment has no place in the formatted output, so formatting would lose it.
    Comments,
    /// Writing the file failed.
    Write,
    /// The worker pool could not be built.
    ThreadPool,
}

/// A policy refusal carried as the payload of an [`io::Error`].
enum Refusal {
    Symlink,
    HardLinks(HardLinkRefused),
}

/// The one place that inspects the payload of an I/O error for a refusal.
fn refusal(error: &io::Error) -> Option<Refusal> {
    let payload = error.get_ref()?;
    if payload.is::<SymlinkRefused>() {
        return Some(Refusal::Symlink);
    }
    match payload.downcast_ref::<AtomicWriteError>() {
        Some(AtomicWriteError::HardLinkRefused(refused)) => Some(Refusal::HardLinks(*refused)),
        _ => None,
    }
}

impl Error {
    /// The error of a failed read of `path`; a refused symlink gets its own variant.
    pub(crate) fn read_failed(path: &Path, source: io::Error) -> Self {
        let path = path.to_path_buf();
        match refusal(&source) {
            Some(Refusal::Symlink) => Self::ReadSymlinkRefused { path },
            Some(Refusal::HardLinks(_)) | None => Self::Io { path, source },
        }
    }

    /// The error of a failed write of `path`; each refusal gets its own variant.
    pub(crate) fn write_failed(path: &Path, source: io::Error) -> Self {
        let path = path.to_path_buf();
        match refusal(&source) {
            Some(Refusal::Symlink) => Self::WriteSymlinkRefused { path },
            Some(Refusal::HardLinks(source)) => Self::HardLinkRefused { path, source },
            None => Self::Write { path, source },
        }
    }

    /// Returns the coarse class of this error.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_parallel::{Error, ErrorKind};
    ///
    /// let error = Error::EmptyDocument { path: "a.yaml".into() };
    /// assert_eq!(error.kind(), ErrorKind::EmptyDocument);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        match self {
            Self::Parse { source, .. } => parse_kind(source),
            Self::Io { .. } | Self::ReadSymlinkRefused { .. } => ErrorKind::Io,
            Self::Decode { .. } => ErrorKind::Decode,
            Self::Format { source, .. } => emit_kind(source),
            #[cfg(feature = "markdown")]
            Self::Markdown { source, .. } => markdown_kind(source),
            Self::EmptyDocument { .. } => ErrorKind::EmptyDocument,
            Self::Write { .. }
            | Self::WriteSymlinkRefused { .. }
            | Self::HardLinkRefused { .. } => ErrorKind::Write,
            Self::InputTooLarge(_) => ErrorKind::Limit,
            Self::ThreadPool(_) => ErrorKind::ThreadPool,
        }
    }
}

const fn emit_kind(error: &fast_yaml_core::EmitError) -> ErrorKind {
    use fast_yaml_core::EmitError;
    match error {
        EmitError::Parse(source) => parse_kind(source),
        EmitError::DepthLimitExceeded { .. }
        | EmitError::AnchorLimitExceeded { .. }
        | EmitError::TagLimitExceeded { .. } => ErrorKind::Limit,
        EmitError::UnsupportedComment { .. } => ErrorKind::Comments,
        EmitError::Format(_) | EmitError::ComplexFlowKey | EmitError::SetAsKey => ErrorKind::Format,
    }
}

#[cfg(feature = "markdown")]
const fn markdown_kind(
    error: &crate::markdown::MarkdownError<fast_yaml_core::EmitError>,
) -> ErrorKind {
    use crate::markdown::MarkdownError;
    match error {
        MarkdownError::Block { cause, .. } => emit_kind(cause),
        MarkdownError::Unstable { .. } => ErrorKind::Format,
    }
}

const fn parse_kind(error: &CoreParseError) -> ErrorKind {
    match error {
        CoreParseError::LimitExceeded { .. } => ErrorKind::Limit,
        CoreParseError::Syntax(_)
        | CoreParseError::Merge { .. }
        | CoreParseError::SetValue { .. }
        | CoreParseError::Key { .. } => ErrorKind::Parse,
    }
}

/// Result type for parallel operations.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use fast_yaml_core::LimitKind;
    use fast_yaml_core::limits::MaxDepth;
    use std::assert_matches;

    #[test]
    fn kind_follows_the_underlying_cause() {
        let limit = || CoreParseError::LimitExceeded {
            kind: LimitKind::Depth(MaxDepth::DEFAULT),
            at: fast_yaml_core::SourcePosition::START,
            document: fast_yaml_core::DocumentIndex::new(0),
        };
        assert_eq!(
            Error::Parse {
                index: 0,
                source: limit()
            }
            .kind(),
            ErrorKind::Limit
        );
        let format = |source| Error::Format {
            path: "f".into(),
            source,
        };
        assert_eq!(
            format(fast_yaml_core::EmitError::Parse(limit())).kind(),
            ErrorKind::Limit
        );
        assert_eq!(
            format(fast_yaml_core::EmitError::DepthLimitExceeded { limit: 2 }).kind(),
            ErrorKind::Limit
        );
        assert_eq!(
            format(fast_yaml_core::EmitError::SetAsKey).kind(),
            ErrorKind::Format
        );
        let syntax = fast_yaml_core::Parser::parse_str("a: [").unwrap_err();
        assert_eq!(
            Error::Parse {
                index: 0,
                source: syntax
            }
            .kind(),
            ErrorKind::Parse
        );
    }

    #[test]
    fn test_refusal_payloads_get_their_own_variants() {
        let path = Path::new("a.yaml");
        let symlink = || io::Error::new(io::ErrorKind::InvalidInput, SymlinkRefused);
        assert_matches!(
            Error::read_failed(path, symlink()),
            Error::ReadSymlinkRefused { .. }
        );
        assert_matches!(
            Error::write_failed(path, symlink()),
            Error::WriteSymlinkRefused { .. }
        );

        let plain = || io::Error::from(io::ErrorKind::PermissionDenied);
        assert_matches!(Error::read_failed(path, plain()), Error::Io { .. });
        assert_matches!(Error::write_failed(path, plain()), Error::Write { .. });
        let other_payload: io::Error = AtomicWriteError::ReadOnly {
            path: path.to_path_buf(),
        }
        .into();
        assert_matches!(
            Error::write_failed(path, other_payload),
            Error::Write { .. }
        );
    }

    #[test]
    fn test_parse_error_display_includes_cause() {
        let err = Error::Parse {
            index: 1,
            source: CoreParseError::LimitExceeded {
                kind: LimitKind::Depth(MaxDepth::DEFAULT),
                at: fast_yaml_core::SourcePosition::START,
                document: fast_yaml_core::DocumentIndex::new(1),
            },
        };
        let text = err.to_string();
        assert_eq!(text.matches("document 2").count(), 1, "{text}");
        assert!(text.contains("nesting depth exceeds 256"), "{text}");
    }
}
