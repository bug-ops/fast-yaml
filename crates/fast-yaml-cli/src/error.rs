use std::fmt;
use std::path::PathBuf;

use fast_yaml_core::fs::{DisplayPath, EscapedText};
use fast_yaml_core::limits::{
    InputTooLarge, MaxAliasBytes, MaxDepth, MaxDocuments, MaxInputBytes, MaxScanAhead,
};
use fast_yaml_core::{EmitError, LimitKind, ParseError};
use fast_yaml_parallel::Error as ParallelError;
use fast_yaml_parallel::markdown::MarkdownError;
use thiserror::Error;

use crate::color::ColorMode;
use crate::convert::JsonToYamlError;

/// Writes one line to stderr and ignores a failure such as a closed pipe.
///
/// `eprintln!` panics when stderr is closed, which would replace the exit code of the run.
pub fn stderr_line(args: std::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}

/// Whether the message the CLI prints for a failed file already names that file.
///
/// A caller adds the path, or a headline that holds it, only when this is `false`, so that a
/// failure names its file once. The messages of [`ParallelError::Format`] and
/// [`ParallelError::Markdown`] hold the path, but the CLI prints only their source, so they
/// count as not naming it.
///
/// # Examples
///
/// ```
/// use fast_yaml_cli::error::names_its_path;
/// use fast_yaml_parallel::Error;
///
/// assert!(names_its_path(&Error::EmptyDocument { path: "a.yaml".into() }));
/// assert!(!names_its_path(&Error::Parse {
///     index: 0,
///     source: fast_yaml_core::Parser::parse_str("a: [").unwrap_err(),
/// }));
/// ```
#[must_use]
pub const fn names_its_path(error: &ParallelError) -> bool {
    match error {
        ParallelError::Io { .. }
        | ParallelError::Write { .. }
        | ParallelError::ReadSymlinkRefused { .. }
        | ParallelError::WriteSymlinkRefused { .. }
        | ParallelError::HardLinkRefused { .. }
        | ParallelError::EmptyDocument { .. } => true,
        ParallelError::Parse { .. }
        | ParallelError::Decode { .. }
        | ParallelError::Format { .. }
        | ParallelError::Markdown { .. }
        | ParallelError::InputTooLarge(_)
        | ParallelError::ThreadPool(_) => false,
    }
}

/// Exit codes for CLI application
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    /// Operation completed successfully
    Success = 0,
    /// A command failed at run time: invalid YAML, I/O, configuration or discovery
    Failure = 1,
    /// Linter found errors
    LintErrors = 2,
    /// `format --dry-run` found files that formatting would change
    WouldChange = 5,
}

/// Why a single path cannot be used as input.
#[derive(Debug, Error)]
pub enum PathError {
    /// IO error during directory traversal
    #[error("failed to read '{}': {source}", DisplayPath::new(.path))]
    IoError {
        /// The path that caused the error
        path: PathBuf,
        /// The underlying IO error
        #[source]
        source: std::io::Error,
    },

    /// Permission denied
    #[error("permission denied: '{}'", DisplayPath::new(.path))]
    PermissionDenied {
        /// The path where permission was denied
        path: PathBuf,
    },

    /// Broken symbolic link
    #[error("broken symbolic link: '{}'", DisplayPath::new(.path))]
    BrokenSymlink {
        /// The path to the broken symlink
        path: PathBuf,
    },

    /// Path does not exist
    #[error("path does not exist: '{}'", DisplayPath::new(.path))]
    PathNotFound {
        /// The path that was not found
        path: PathBuf,
    },

    /// A path that must name a regular file does not (for example a directory on stdin)
    #[error("not a regular file: '{}'", DisplayPath::new(.path))]
    NotAFile {
        /// The offending path
        path: PathBuf,
    },

    /// An explicitly named file is rejected by the include patterns
    #[error(
        "not matched by the include patterns (default: *.yaml, *.yml; see --include): '{}'",
        DisplayPath::new(.path)
    )]
    NotIncluded {
        /// The rejected path
        path: PathBuf,
    },
}

impl PathError {
    /// The path that cannot be used.
    #[must_use]
    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::IoError { path, .. }
            | Self::PermissionDenied { path }
            | Self::BrokenSymlink { path }
            | Self::PathNotFound { path }
            | Self::NotAFile { path }
            | Self::NotIncluded { path } => path,
        }
    }
}

/// Why a `--stdin-files` line was rejected.
#[derive(Debug, Error)]
pub enum StdinLineCause {
    /// The line exceeds the length limit
    #[error("line exceeds {max} bytes")]
    TooLong {
        /// The limit in bytes
        max: usize,
    },

    /// The path on the line cannot be used
    #[error(transparent)]
    Path(#[from] PathError),
}

impl DiscoveryError {
    /// The single input path that failed, when the error is about one.
    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Path(error) => Some(error.path()),
            Self::SymlinkedRoot { root, .. } => Some(root),
            _ => None,
        }
    }
}

/// Errors that can occur during file discovery.
#[derive(Debug, Error)]
pub enum DiscoveryError {
    /// Invalid globset pattern (from include/exclude patterns)
    #[error("invalid glob pattern '{}': {source}", EscapedText(.pattern))]
    InvalidPattern {
        /// The pattern that was invalid
        pattern: String,
        /// The underlying error
        #[source]
        source: globset::Error,
    },

    /// A single path cannot be used as input
    #[error(transparent)]
    Path(#[from] PathError),

    /// A `--stdin-files` line was rejected
    #[error("rejected --stdin-files line {line}")]
    StdinLine {
        /// 1-based line number
        line: usize,
        /// Why the line was rejected
        #[source]
        cause: StdinLineCause,
    },

    /// A directory argument or the literal base of a glob goes through a symbolic link
    #[error(
        "refusing to search '{}': '{}' is a symbolic link; pass the directory it points to",
        DisplayPath::new(.root),
        DisplayPath::new(.link)
    )]
    SymlinkedRoot {
        /// The directory the search would start from
        root: PathBuf,
        /// The link on the way to it
        link: PathBuf,
    },

    /// Glob pattern matched nothing
    #[error("glob pattern matched no files: '{}'", EscapedText(.pattern))]
    GlobNoMatch {
        /// The pattern that matched nothing
        pattern: String,
    },

    /// Every input was empty or filtered out by include or exclude patterns
    #[error(
        "no YAML files found: every input was empty or filtered out by include/exclude patterns"
    )]
    NoYamlFiles,

    /// Glob pattern is malformed
    #[error("invalid glob pattern '{}': {source}", EscapedText(.pattern))]
    GlobSyntax {
        /// The malformed pattern
        pattern: String,
        /// The underlying error
        #[source]
        source: glob::PatternError,
    },

    /// Batch flags were given without any input source
    #[error(
        "batch options (--jobs, --include, --exclude) need input: pass at least one path (or use --stdin-files)"
    )]
    NoInput,

    /// Error reading from stdin
    #[error("failed to read file list from stdin: {source}")]
    StdinError {
        /// The underlying IO error
        #[source]
        source: std::io::Error,
    },

    /// Too many paths provided
    #[error("exceeded maximum of {max} paths")]
    TooManyPaths {
        /// The maximum allowed
        max: usize,
    },
}

impl ExitCode {
    /// Converts exit code to i32 for use with `std::process::exit`
    pub const fn as_i32(self) -> i32 {
        self as i32
    }
}

/// What the CLI was doing when a failure happened; its text heads the error chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doing {
    /// Reading a named input file.
    ReadFile(PathBuf),
    /// Reading stdin.
    ReadStdin,
    /// Writing a result to stdout or stderr.
    WriteOutput,
    /// Writing a result to a file.
    WriteFile(PathBuf),
    /// Moving a finished output file into place.
    WriteOutputFile,
    /// Writing a lint report.
    WriteLintOutput,
    /// Writing a per-file failure to stderr.
    WriteStderr,
    /// Writing the diff of `lint --diff`.
    WriteDiff,
    /// Formatting an input that has no path to name.
    FormatYaml,
    /// Formatting a Markdown file.
    FormatFile(PathBuf),
    /// Parsing the input.
    ParseYaml,
    /// Serializing the JSON result.
    SerializeJson,
    /// Linting the input.
    LintYaml,
    /// Linting one file for `lint --diff`.
    LintFile(PathBuf),
    /// Compiling the include and exclude patterns.
    InitDiscovery,
    /// Listing the files of a batch.
    DiscoverFiles,
    /// Building the worker pool.
    BuildThreadPool,
    /// Loading a config file.
    LoadConfig(PathBuf),
    /// Making a path absolute.
    ResolvePath(PathBuf),
    /// Waiting for the language server's reader and writer.
    JoinLspStreams,
}

impl fmt::Display for Doing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadFile(path) => write!(f, "Failed to read file: {}", DisplayPath::new(path)),
            Self::ReadStdin => f.write_str("Failed to read from stdin"),
            Self::WriteOutput => f.write_str("Failed to write output"),
            Self::WriteFile(path) => write!(f, "Failed to write file: {}", DisplayPath::new(path)),
            Self::WriteOutputFile => f.write_str("Failed to write the output file"),
            Self::WriteLintOutput => f.write_str("Failed to write lint output"),
            Self::WriteStderr => f.write_str("Failed to write to stderr"),
            Self::WriteDiff => f.write_str("Failed to write the diff"),
            Self::FormatYaml => f.write_str("Failed to format YAML"),
            Self::FormatFile(path) => write!(f, "Failed to format '{}'", DisplayPath::new(path)),
            Self::ParseYaml => f.write_str("Failed to parse YAML"),
            Self::SerializeJson => f.write_str("Failed to serialize JSON"),
            Self::LintYaml => f.write_str("Failed to lint YAML"),
            Self::LintFile(path) => write!(f, "failed to lint '{}'", DisplayPath::new(path)),
            Self::InitDiscovery => f.write_str("Failed to initialize file discovery"),
            Self::DiscoverFiles => f.write_str("Failed to discover files"),
            Self::BuildThreadPool => f.write_str("Failed to build thread pool"),
            Self::LoadConfig(path) => {
                write!(f, "failed to load config file '{}'", DisplayPath::new(path))
            }
            Self::ResolvePath(path) => {
                write!(f, "failed to resolve '{}'", DisplayPath::new(path))
            }
            Self::JoinLspStreams => f.write_str("the language server streams failed"),
        }
    }
}

/// Why the command line cannot be run as given, or would destroy an input.
#[derive(Debug, Error)]
pub enum UsageError {
    /// `-i` was given for a command whose input is not a file.
    #[error("--in-place requires a file argument")]
    InPlaceWithoutFile,

    /// `fy format -i` was given without a file.
    #[error("--in-place (-i) requires a file argument")]
    InPlaceWithStdin,

    /// Several files were given to `fy format` with neither `-i` nor `--dry-run`.
    #[error("use -i to format files in-place or --dry-run to preview changes")]
    BatchWithoutWriteMode,

    /// `--output` names a file that is also read.
    #[error(
        "--output '{}' is also an input file; refusing to overwrite it",
        DisplayPath::new(.0)
    )]
    OutputIsInput(PathBuf),
}

/// A failed command, typed so that hints, advice and the printed chain need no downcasts.
///
/// Every wrapped error keeps its own message and source chain; [`CliError::Context`] puts what
/// the CLI was doing in front of them.
///
/// The variants from `Lint` to `ClientGone` exist only with the `linter` feature. Cargo unifies
/// features, so an exhaustive `match` must be written for a build that enables it.
///
/// # Examples
///
/// ```
/// use fast_yaml_cli::error::{CliError, Doing, WhileDoing as _};
///
/// let failed: Result<(), std::io::Error> = Err(std::io::Error::other("disk full"));
/// let error = failed.doing(|| Doing::WriteOutput).unwrap_err();
/// assert_eq!(error.one_line(), "Failed to write output: disk full");
/// ```
#[derive(Debug, Error)]
pub enum CliError {
    /// A failure of one step, headed by what the CLI was doing.
    #[error("{doing}")]
    Context {
        /// The step that failed.
        doing: Doing,
        /// Why it failed.
        #[source]
        source: Box<Self>,
    },

    /// The input is not valid YAML or exceeds a parse limit.
    #[error(transparent)]
    Parse(#[from] fast_yaml_core::ParseError),

    /// Emitting YAML failed.
    #[error(transparent)]
    Emit(#[from] fast_yaml_core::EmitError),

    /// Formatting a YAML block of a Markdown input failed.
    #[error(transparent)]
    Markdown(#[from] MarkdownError<fast_yaml_core::EmitError>),

    /// The input exceeds `--max-input-bytes`.
    #[error(transparent)]
    InputTooLarge(#[from] InputTooLarge),

    /// The input is not UTF-8 text.
    #[error(transparent)]
    Decode(#[from] fast_yaml_core::DecodeError),

    /// Stdin could not be read.
    #[error(transparent)]
    ReadInput(#[from] fast_yaml_core::fs::ReadFileError),

    /// A file operation of the parallel engine failed.
    #[error(transparent)]
    Parallel(#[from] fast_yaml_parallel::Error),

    /// The files of a batch could not be listed.
    #[error(transparent)]
    Discovery(#[from] DiscoveryError),

    /// An I/O operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// A value has no JSON form.
    #[error(transparent)]
    ToJson(#[from] fast_yaml_core::JsonError),

    /// Serializing JSON failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),

    /// JSON could not be converted to YAML.
    #[error(transparent)]
    JsonToYaml(#[from] JsonToYamlError),

    /// The stream of `fy convert json` holds no document.
    #[error("Empty YAML document")]
    EmptyStream,

    /// The command cannot be run as given.
    #[error(transparent)]
    Usage(#[from] UsageError),

    /// Linting failed.
    #[cfg(feature = "linter")]
    #[error(transparent)]
    Lint(#[from] fast_yaml_linter::LintError),

    /// A config file could not be loaded.
    #[cfg(feature = "linter")]
    #[error(transparent)]
    ConfigFile(#[from] fast_yaml_linter::ConfigFileError),

    /// A JSON Schema could not be loaded.
    #[cfg(feature = "linter")]
    #[error(transparent)]
    Schema(#[from] fast_yaml_linter::SchemaError),

    /// A report path is not absolute.
    #[cfg(feature = "linter")]
    #[error(transparent)]
    ReportPath(#[from] fast_yaml_linter::formatter::NotAbsolute),

    /// The language server protocol was broken.
    #[cfg(feature = "linter")]
    #[error(transparent)]
    Lsp(#[from] lsp_server::ProtocolError),

    /// The language server client closed the connection.
    #[cfg(feature = "linter")]
    #[error("the client is gone")]
    ClientGone,
}

/// The result of a command step.
pub type Result<T, E = CliError> = std::result::Result<T, E>;

/// Names what a fallible step was doing.
pub trait WhileDoing<T> {
    /// Wraps a failure in [`CliError::Context`]; `doing` runs only on failure.
    fn doing(self, doing: impl FnOnce() -> Doing) -> Result<T>;
}

impl<T, E: Into<CliError>> WhileDoing<T> for Result<T, E> {
    fn doing(self, doing: impl FnOnce() -> Doing) -> Result<T> {
        self.map_err(|source| CliError::Context {
            doing: doing(),
            source: Box::new(source.into()),
        })
    }
}

impl CliError {
    /// The message and then each cause, outermost first, leaving out a cause whose text an
    /// earlier message already holds.
    #[must_use]
    pub fn messages(&self) -> Vec<String> {
        let mut messages = vec![self.to_string()];
        for cause in std::iter::successors(std::error::Error::source(self), |e| e.source()) {
            let cause = cause.to_string();
            if !messages.iter().any(|message| message.contains(&cause)) {
                messages.push(cause);
            }
        }
        messages
    }

    /// [`Self::messages`] joined by `": "`, for a report or a warning that has one line.
    #[must_use]
    pub fn one_line(&self) -> String {
        self.messages().join(": ")
    }
}

/// The CLI flag that raises the limit a parse error ran into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaiseHint {
    /// `--max-depth`
    MaxDepth,
    /// `--max-alias-bytes`
    MaxAliasBytes,
    /// `--max-input-bytes`
    MaxInputBytes,
    /// `--max-scan-ahead`
    MaxScanAhead,
    /// `--max-documents`
    MaxDocuments,
    /// `--max-lint-nodes`
    MaxLintNodes,
}

impl fmt::Display for RaiseHint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MaxDepth => "raise with --max-depth",
            Self::MaxAliasBytes => "raise with --max-alias-bytes",
            Self::MaxInputBytes => "raise with --max-input-bytes or the max-input-bytes config key",
            Self::MaxScanAhead => "raise with --max-scan-ahead or the max-scan-ahead config key",
            Self::MaxDocuments => "raise with --max-documents",
            Self::MaxLintNodes => "raise with --max-lint-nodes",
        })
    }
}

impl RaiseHint {
    /// The flag that would let a failed command pass.
    ///
    /// Tag, output and dump-node limits have no CLI flag and yield `None`, as do config file
    /// failures, which always use the default limits, and limits already at their maximum.
    #[must_use]
    pub fn of(error: &CliError) -> Option<Self> {
        match error {
            CliError::Context { source, .. } => Self::of(source),
            CliError::Parse(error) => Self::of_parse(error),
            CliError::Emit(error) | CliError::JsonToYaml(JsonToYamlError::Emit(error)) => {
                Self::of_emit(error)
            }
            CliError::InputTooLarge(error) => Self::of_input(*error),
            CliError::Markdown(error) => Self::of_markdown(error),
            CliError::Parallel(error) => Self::of_parallel(error),
            #[cfg(feature = "linter")]
            CliError::Lint(error) => Self::of_lint(error),
            CliError::JsonToYaml(
                JsonToYamlError::TooManyNodes { .. }
                | JsonToYamlError::TooMuchIndentation { .. }
                | JsonToYamlError::Parse(_),
            )
            | CliError::Decode(_)
            | CliError::ReadInput(_)
            | CliError::Discovery(_)
            | CliError::Io(_)
            | CliError::ToJson(_)
            | CliError::Json(_)
            | CliError::EmptyStream
            | CliError::Usage(_) => None,
            #[cfg(feature = "linter")]
            CliError::ConfigFile(_)
            | CliError::Schema(_)
            | CliError::ReportPath(_)
            | CliError::Lsp(_)
            | CliError::ClientGone => None,
        }
    }

    /// [`Self::of`] for one failed file of a batch.
    #[must_use]
    pub const fn of_parallel(error: &ParallelError) -> Option<Self> {
        match error {
            ParallelError::Parse { source, .. } => Self::of_parse(source),
            ParallelError::Format { source, .. } => Self::of_emit(source),
            ParallelError::InputTooLarge(error) => Self::of_input(*error),
            ParallelError::Markdown { source, .. } => Self::of_markdown(source),
            ParallelError::Io { .. }
            | ParallelError::Decode { .. }
            | ParallelError::EmptyDocument { .. }
            | ParallelError::Write { .. }
            | ParallelError::ReadSymlinkRefused { .. }
            | ParallelError::WriteSymlinkRefused { .. }
            | ParallelError::HardLinkRefused { .. }
            | ParallelError::ThreadPool(_) => None,
        }
    }

    /// [`Self::of`] for one file of a batch that could not be linted.
    #[cfg(feature = "linter")]
    #[must_use]
    pub const fn of_lint(error: &fast_yaml_linter::LintError) -> Option<Self> {
        use fast_yaml_linter::LintError;
        match error {
            LintError::ParseError(error) => Self::of_parse(error),
            LintError::InputTooLarge(error) => Self::of_input(*error),
            LintError::TooManyNodes { .. } => Some(Self::MaxLintNodes),
        }
    }

    const fn of_input(error: InputTooLarge) -> Option<Self> {
        if error.limit.get() < MaxInputBytes::MAX.get() {
            Some(Self::MaxInputBytes)
        } else {
            None
        }
    }

    const fn of_markdown(error: &MarkdownError<EmitError>) -> Option<Self> {
        match error {
            MarkdownError::Block { cause, .. } => Self::of_emit(cause),
            MarkdownError::Unstable { .. } => None,
        }
    }

    const fn of_emit(error: &EmitError) -> Option<Self> {
        match error {
            EmitError::Parse(error) => Self::of_parse(error),
            EmitError::Format { .. }
            | EmitError::ComplexFlowKey
            | EmitError::SetAsKey
            | EmitError::DepthLimitExceeded { .. }
            | EmitError::AnchorLimitExceeded { .. }
            | EmitError::TagLimitExceeded { .. }
            | EmitError::UnsupportedComment { .. } => None,
        }
    }

    const fn of_parse(error: &ParseError) -> Option<Self> {
        let kind = match error {
            ParseError::LimitExceeded { kind, .. } => *kind,
            ParseError::Syntax { .. }
            | ParseError::Merge { .. }
            | ParseError::SetValue { .. }
            | ParseError::Key { .. } => return None,
        };
        let (hint, raisable) = match kind {
            LimitKind::Depth(limit) => (Self::MaxDepth, limit.get() < MaxDepth::MAX.get()),
            LimitKind::AliasBytes(limit) | LimitKind::AnchorCopies(limit) => {
                (Self::MaxAliasBytes, limit.get() < MaxAliasBytes::MAX.get())
            }
            LimitKind::ScanAhead(limit) => {
                (Self::MaxScanAhead, limit.get() < MaxScanAhead::MAX.get())
            }
            LimitKind::Documents(limit) => {
                (Self::MaxDocuments, limit.get() < MaxDocuments::MAX.get())
            }
            LimitKind::TagBytes(_)
            | LimitKind::OutputBytes(_)
            | LimitKind::DumpNodes(_)
            | LimitKind::FlowNesting => return None,
        };
        if raisable { Some(hint) } else { None }
    }
}

/// Renders a command failure: its message, the causes that add to it and the raise hint.
#[must_use]
#[cfg_attr(
    not(feature = "colors"),
    expect(unused_variables, reason = "only the colors feature reads color")
)]
pub fn format_error(err: &CliError, color: ColorMode) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    let hint = RaiseHint::of(err);
    let messages = err.messages();
    let mut messages = messages.iter();
    let headline = messages.next().map_or("", String::as_str);

    #[cfg(feature = "colors")]
    if color == ColorMode::Ansi {
        use colored::Colorize;
        let _ = writeln!(output, "{} {headline}", "error:".red().bold());

        for (i, cause) in messages.enumerate() {
            let _ = writeln!(
                output,
                "  {}{} {}",
                "caused by".dimmed(),
                format!("[{i}]").dimmed(),
                cause.dimmed()
            );
        }
        if let Some(hint) = hint {
            let _ = writeln!(output, "  {} {hint}", "hint:".yellow());
        }
        return output;
    }

    // Fallback for no-color or when colors feature is disabled
    let _ = writeln!(output, "error: {headline}");

    for (i, cause) in messages.enumerate() {
        let _ = writeln!(output, "  caused by[{i}] {cause}");
    }

    if let Some(hint) = hint {
        let _ = writeln!(output, "  hint: {hint}");
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_exit_code_values() {
        assert_eq!(ExitCode::Success.as_i32(), 0);
        assert_eq!(ExitCode::Failure.as_i32(), 1);
        assert_eq!(ExitCode::LintErrors.as_i32(), 2);
        assert_eq!(ExitCode::WouldChange.as_i32(), 5);
    }

    #[test]
    fn test_every_doing_renders_its_step_and_path() {
        let path = || PathBuf::from("a.yaml");
        let cases = [
            (Doing::ReadFile(path()), "Failed to read file: a.yaml"),
            (Doing::ReadStdin, "Failed to read from stdin"),
            (Doing::WriteOutput, "Failed to write output"),
            (Doing::WriteFile(path()), "Failed to write file: a.yaml"),
            (Doing::WriteOutputFile, "Failed to write the output file"),
            (Doing::WriteLintOutput, "Failed to write lint output"),
            (Doing::WriteStderr, "Failed to write to stderr"),
            (Doing::WriteDiff, "Failed to write the diff"),
            (Doing::FormatYaml, "Failed to format YAML"),
            (Doing::FormatFile(path()), "Failed to format 'a.yaml'"),
            (Doing::ParseYaml, "Failed to parse YAML"),
            (Doing::SerializeJson, "Failed to serialize JSON"),
            (Doing::LintYaml, "Failed to lint YAML"),
            (Doing::LintFile(path()), "failed to lint 'a.yaml'"),
            (Doing::InitDiscovery, "Failed to initialize file discovery"),
            (Doing::DiscoverFiles, "Failed to discover files"),
            (Doing::BuildThreadPool, "Failed to build thread pool"),
            (
                Doing::LoadConfig(path()),
                "failed to load config file 'a.yaml'",
            ),
            (Doing::ResolvePath(path()), "failed to resolve 'a.yaml'"),
            (Doing::JoinLspStreams, "the language server streams failed"),
        ];
        for (doing, text) in cases {
            assert_eq!(doing.to_string(), text, "{doing:?}");
        }
    }

    #[test]
    #[cfg(feature = "linter")]
    fn test_no_raise_hint_for_config_file_failures() {
        use fast_yaml_core::limits::MaxDepth;
        use fast_yaml_core::{LimitKind, ParseError};
        let error = fast_yaml_linter::ConfigFileError::Rejected {
            path: "c.yaml".into(),
            source: ParseError::LimitExceeded {
                kind: LimitKind::Depth(MaxDepth::DEFAULT),
                at: fast_yaml_core::SourcePosition::START,
                document: fast_yaml_core::DocumentIndex::FIRST,
            },
        };
        assert_eq!(RaiseHint::of(&error.into()), None);
    }

    #[test]
    fn test_raise_hint_for_depth_and_alias_only() {
        use fast_yaml_core::limits::{
            MaxAliasBytes, MaxDepth, MaxDocuments, MaxScanAhead, MaxTagBytes,
        };
        use fast_yaml_core::{LimitKind, ParseError};
        let limit = |kind| {
            CliError::from(ParseError::LimitExceeded {
                kind,
                at: fast_yaml_core::SourcePosition::START,
                document: fast_yaml_core::DocumentIndex::FIRST,
            })
        };
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::Depth(MaxDepth::DEFAULT))),
            Some(RaiseHint::MaxDepth)
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::AliasBytes(MaxAliasBytes::DEFAULT))),
            Some(RaiseHint::MaxAliasBytes)
        );
        assert_eq!(RaiseHint::of(&limit(LimitKind::Depth(MaxDepth::MAX))), None);
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::AliasBytes(MaxAliasBytes::MAX))),
            None
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::TagBytes(MaxTagBytes::DEFAULT))),
            None
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::ScanAhead(MaxScanAhead::DEFAULT))),
            Some(RaiseHint::MaxScanAhead)
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::ScanAhead(MaxScanAhead::MAX))),
            None
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::Documents(MaxDocuments::DEFAULT))),
            Some(RaiseHint::MaxDocuments)
        );
        assert_eq!(
            RaiseHint::of(&limit(LimitKind::Documents(MaxDocuments::MAX))),
            None
        );
    }

    #[test]
    fn test_raise_hint_for_input_limit_through_wrappers() {
        use fast_yaml_core::limits::{InputTooLarge, MaxInputBytes};
        let too_large = |limit| InputTooLarge { size: 99, limit };
        let small = MaxInputBytes::new(8).unwrap();
        let expected = Some(RaiseHint::MaxInputBytes);
        assert_eq!(RaiseHint::of(&too_large(small).into()), expected);
        assert_eq!(
            RaiseHint::of_parallel(&ParallelError::InputTooLarge(too_large(small))),
            expected
        );
        assert_eq!(RaiseHint::of(&too_large(MaxInputBytes::MAX).into()), None);
        let nested = Err::<(), _>(too_large(small))
            .doing(|| Doing::ReadStdin)
            .doing(|| Doing::ParseYaml)
            .unwrap_err();
        assert_eq!(RaiseHint::of(&nested), expected);
    }

    #[test]
    #[cfg(feature = "linter")]
    fn test_raise_hint_unwraps_lint_error() {
        use fast_yaml_core::limits::{InputTooLarge, MaxDepth, MaxInputBytes};
        use fast_yaml_core::{LimitKind, ParseError};
        use fast_yaml_linter::LintError;
        let size = InputTooLarge {
            size: 99,
            limit: MaxInputBytes::new(8).unwrap(),
        };
        assert_eq!(
            RaiseHint::of(&LintError::InputTooLarge(size).into()),
            Some(RaiseHint::MaxInputBytes)
        );
        let depth = ParseError::LimitExceeded {
            kind: LimitKind::Depth(MaxDepth::DEFAULT),
            at: fast_yaml_core::SourcePosition::START,
            document: fast_yaml_core::DocumentIndex::FIRST,
        };
        assert_eq!(
            RaiseHint::of_lint(&LintError::ParseError(depth)),
            Some(RaiseHint::MaxDepth)
        );
    }

    #[test]
    fn test_format_error_no_color() {
        let err = CliError::Io(std::io::Error::other("test error"));
        let formatted = format_error(&err, ColorMode::Plain);
        assert_eq!(formatted, "error: test error\n");
    }

    #[test]
    fn test_format_error_with_chain() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file not found");
        let err = Err::<(), _>(io_err)
            .doing(|| Doing::LoadConfig("c.yaml".into()))
            .unwrap_err();
        assert_eq!(
            format_error(&err, ColorMode::Plain),
            "error: failed to load config file 'c.yaml'\n  caused by[0] file not found\n"
        );
    }

    #[test]
    fn test_a_cause_already_in_an_earlier_message_is_left_out() {
        let bytes = std::hint::black_box(vec![b'a', 0xFF]);
        let decode = fast_yaml_core::DecodeError::from(std::str::from_utf8(&bytes).unwrap_err());
        let err = Err::<(), _>(ParallelError::Decode {
            path: "d.yaml".into(),
            source: decode,
        })
        .doing(|| Doing::ReadFile("d.yaml".into()))
        .unwrap_err();
        let messages = err.messages();
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(
            err.one_line().matches("invalid utf-8 sequence").count(),
            1,
            "{err:?}"
        );
    }

    #[test]
    fn test_names_its_path_agrees_with_the_messages() {
        let path = || PathBuf::from("named.yaml");
        let io = || std::io::Error::other("denied");
        let bytes = std::hint::black_box(vec![0xFF]);
        let decode = fast_yaml_core::DecodeError::from(std::str::from_utf8(&bytes).unwrap_err());
        let errors = [
            ParallelError::Io {
                path: path(),
                source: io(),
            },
            ParallelError::Write {
                path: path(),
                source: io(),
            },
            ParallelError::ReadSymlinkRefused { path: path() },
            ParallelError::WriteSymlinkRefused { path: path() },
            ParallelError::EmptyDocument { path: path() },
            ParallelError::Decode {
                path: path(),
                source: decode,
            },
            ParallelError::InputTooLarge(InputTooLarge {
                size: 3,
                limit: MaxInputBytes::new(2).unwrap(),
            }),
        ];
        for error in errors {
            let message = error.to_string();
            assert_eq!(
                names_its_path(&error),
                message.contains("named.yaml"),
                "{message}"
            );
        }
    }

    #[test]
    fn test_markdown_block_failures_carry_the_hint_of_their_cause() {
        let block = |limit| MarkdownError::Block {
            line: 1,
            cause: EmitError::Parse(ParseError::LimitExceeded {
                kind: LimitKind::Depth(limit),
                at: fast_yaml_core::SourcePosition::START,
                document: fast_yaml_core::DocumentIndex::FIRST,
            }),
        };
        let batch = |source| ParallelError::Markdown {
            path: "a.md".into(),
            source,
        };
        assert_eq!(
            RaiseHint::of(&block(MaxDepth::DEFAULT).into()),
            Some(RaiseHint::MaxDepth)
        );
        assert_eq!(
            RaiseHint::of_parallel(&batch(block(MaxDepth::DEFAULT))),
            Some(RaiseHint::MaxDepth)
        );
        assert_eq!(RaiseHint::of(&block(MaxDepth::MAX).into()), None);
        assert_eq!(
            RaiseHint::of_parallel(&batch(MarkdownError::Unstable { line: 1 })),
            None
        );
    }

    #[test]
    #[cfg(feature = "colors")]
    fn test_format_error_colors_only_in_ansi_mode() {
        use fast_yaml_core::limits::MaxDocuments;
        use fast_yaml_core::{LimitKind, ParseError};
        let err = Err::<(), _>(ParseError::LimitExceeded {
            kind: LimitKind::Documents(MaxDocuments::DEFAULT),
            at: fast_yaml_core::SourcePosition::START,
            document: fast_yaml_core::DocumentIndex::FIRST,
        })
        .doing(|| Doing::ParseYaml)
        .unwrap_err();

        colored::control::set_override(true);
        let ansi = format_error(&err, ColorMode::Ansi);
        let plain = format_error(&err, ColorMode::Plain);
        colored::control::unset_override();

        assert!(ansi.contains("\x1b["), "{ansi:?}");
        assert!(!plain.contains('\x1b'), "{plain:?}");
        for part in ["Failed to parse YAML", "caused by", "--max-documents"] {
            assert!(ansi.contains(part) && plain.contains(part), "{part}");
        }
    }
}
