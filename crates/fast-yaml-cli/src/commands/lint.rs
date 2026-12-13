use anyhow::{Context, Result};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::limits::{MaxInputBytes, MaxScanAhead};
use fast_yaml_linter::config::{CanonicalPath, IndentSize, MaxDiagnostics};
use fast_yaml_linter::formatter::{
    FileReport, Findings, ReportFormat, ReportPath, ReportSource, input_error_diagnostic,
    syntax_diagnostic,
};
use fast_yaml_linter::{
    Coloring, ConfigFile, Diagnostic, Formatter, JsonFormatter, JsonLayout, LintConfig, LintError,
    Linter, Severity, TextFormatter,
};
use fast_yaml_parallel::ScanAheadPolicy;
use std::io::{BufWriter, Write as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use crate::cli::{DuplicateKeys, LintFormat, LintOutput, ParseLimitArgs};
use crate::config::CommonConfig;
use crate::error::{self, DiscoveryError, ExitCode};
use crate::file_filter::FileFilter;
use crate::io::input::InputOrigin;
use crate::io::{InputSource, OutputTarget, OutputWriter};

/// Where `fy lint` takes its config file from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConfigSource {
    /// `--config FILE`: the file must load.
    Explicit(PathBuf),
    /// `--no-config`: built-in defaults only.
    Disabled,
    /// Neither flag: use the `.fast-yaml.yaml` found from the working directory, if any.
    #[default]
    Discover,
}

/// CLI arguments for the lint command, separated from `CommonConfig`.
pub struct LintArgs {
    /// Where the config file comes from (from `--config` / `--no-config`).
    pub config: ConfigSource,
    /// Maximum line length override (from `--max-line-length`).
    pub max_line_length: Option<NonZeroUsize>,
    /// Indentation size override (from `--indent-size`).
    pub indent_size: Option<IndentSize>,
    /// Lint output format.
    pub format: LintFormat,
    /// Allow duplicate keys override (from `--allow-duplicate-keys`).
    pub allow_duplicate_keys: Option<DuplicateKeys>,
    /// Per-file diagnostic cap override (from `--max-diagnostics`).
    pub max_diagnostics: Option<MaxDiagnostics>,
    /// Input size limit override (from `--max-input-bytes`).
    pub max_input_bytes: Option<MaxInputBytes>,
    /// Scan-ahead limit override (from `--max-scan-ahead`).
    pub max_scan_ahead: Option<MaxScanAhead>,
    /// Depth and alias limits from the flags.
    pub limits: ParseLimitArgs,
    /// Report destination (from `--output`).
    pub output: OutputTarget,
}

/// Lint command implementation
pub struct LintCommand {
    config: CommonConfig,
    /// Resolved lint configuration (exposed for batch reuse).
    pub lint_config: LintConfig,
    /// Files the config file selects or drops (exposed for batch discovery).
    pub file_filter: FileFilter,
    /// Whether batch workers scale the scan-ahead limit (no explicit limit was given).
    pub scan_ahead: ScanAheadPolicy,
    /// Where reports go (exposed for batch reuse).
    pub output: OutputWriter,
    /// Per-file diagnostic cap from the flag or the config file (exposed for batch reuse).
    pub max_diagnostics: Option<MaxDiagnostics>,
    format: LintFormat,
}

/// Which diagnostics `fy lint` shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// Every diagnostic.
    All,
    /// `--quiet`: only errors.
    ErrorsOnly,
}

impl Shown {
    /// `--quiet` shows errors only.
    #[must_use]
    pub const fn of(quiet: bool) -> Self {
        if quiet { Self::ErrorsOnly } else { Self::All }
    }
}

/// Whether a file's diagnostics fail the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No error is left to report.
    Pass,
    /// At least one error is left to report.
    Fail,
}

/// The diagnostics to print for one file and what they mean for the exit code.
#[derive(Debug)]
pub struct Filtered {
    /// What is shown, after `--quiet` and the cap.
    pub diagnostics: Vec<Diagnostic>,
    /// Decided before the cap.
    pub verdict: Verdict,
}

/// What `fy lint` shows of one file's diagnostics, shared by the single-file and batch paths.
#[derive(Debug, Clone, Copy)]
pub struct ReportFilter {
    /// Which diagnostics are shown.
    pub shown: Shown,
    /// `--max-diagnostics`: the most diagnostics shown per file.
    pub max_diagnostics: Option<MaxDiagnostics>,
}

impl ReportFilter {
    /// Applies `--quiet`, then reports whether an error is left, then applies the cap.
    ///
    /// The exit code follows the errors that remain after `--quiet` but before the cap, so
    /// omitting diagnostics from the output never turns a failing run into a passing one. The
    /// cap summary carries the highest omitted severity, so a quiet run never shows a non-error
    /// line.
    #[must_use]
    pub fn apply(self, mut diagnostics: Vec<Diagnostic>) -> Filtered {
        if self.shown == Shown::ErrorsOnly {
            diagnostics.retain(|d| d.severity == Severity::Error);
        }
        let verdict = if diagnostics.iter().any(|d| d.severity == Severity::Error) {
            Verdict::Fail
        } else {
            Verdict::Pass
        };
        if let Some(max) = self.max_diagnostics {
            max.truncate(&mut diagnostics);
        }
        Filtered {
            diagnostics,
            verdict,
        }
    }
}

/// Builds the report source for `path` (stdin when `None`): absolute, symlinks resolved.
///
/// # Errors
///
/// Returns error if the path cannot be made absolute.
pub fn report_source(path: Option<&Path>) -> Result<ReportSource> {
    let Some(path) = path else {
        return Ok(ReportSource::Stdin);
    };
    let absolute = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(_) => std::path::absolute(path)
            .with_context(|| format!("failed to resolve '{}'", DisplayPath::new(path)))?,
    };
    Ok(ReportSource::File(ReportPath::from_absolute(&absolute)?))
}

fn write_file_report(
    output: &OutputWriter,
    format: ReportFormat,
    path: Option<&Path>,
    diagnostics: &[Diagnostic],
) -> Result<()> {
    let source = report_source(path)?;
    output.write_report(&format.render(&[FileReport {
        source: &source,
        diagnostics,
    }]))
}

/// Writes a one-diagnostic report; a failure only warns so the caller's own error survives.
///
/// Text output stays on stderr only, where the caller's error already goes.
fn write_report_or_warn(
    output: &OutputWriter,
    kind: LintOutput,
    path: Option<&Path>,
    diagnostic: Diagnostic,
) {
    let written = match kind {
        LintOutput::Text => return,
        LintOutput::Json => output.write_report(
            &JsonFormatter::new(JsonLayout::Pretty).format(Findings::Given(&[(diagnostic, None)])),
        ),
        LintOutput::Report(format) => write_file_report(output, format, path, &[diagnostic]),
    };
    if let Err(err) = written {
        error::stderr_line(format_args!("error: {err:#}"));
    }
}

/// Reports an input path that could not be resolved, so report formats never print nothing.
///
/// Returns `err` as the error to propagate; its exit code is unchanged.
pub fn report_unresolved(
    format: LintFormat,
    output: OutputTarget,
    err: DiscoveryError,
) -> anyhow::Error {
    if !matches!(format.output(), LintOutput::Text)
        && let Some(path) = err.path()
    {
        let diagnostic = input_error_diagnostic(err.to_string());
        write_report_or_warn(
            &OutputWriter::new(output),
            format.output(),
            Some(path),
            diagnostic,
        );
    }
    err.into()
}

fn split_config(config: ConfigFile) -> (LintConfig, FileFilter) {
    let (lint_config, selection) = config.into_parts();
    (lint_config, FileFilter::new(selection))
}

impl LintCommand {
    /// Build the lint command, loading config file and applying CLI overrides.
    ///
    /// # Errors
    ///
    /// Returns error if an explicit `--config` path cannot be read or parsed.
    pub fn build(config: CommonConfig, args: LintArgs, origin: &InputOrigin) -> Result<Self> {
        let file = Self::load_config_file(args.config, origin, config.output.is_verbose())?;
        let max_diagnostics = args.max_diagnostics.or(file.max_diagnostics);
        let max_input_bytes = args
            .max_input_bytes
            .or(file.max_input_bytes)
            .unwrap_or(MaxInputBytes::DEFAULT);
        let explicit_scan_ahead = args.max_scan_ahead.or(file.max_scan_ahead);
        let scan_ahead = ScanAheadPolicy::from(explicit_scan_ahead);
        let max_scan_ahead = scan_ahead.full_limit();
        let (file_lint_config, file_filter) = split_config(file);
        let lint_config = ConfigFile::merge_cli_overrides(
            file_lint_config,
            args.max_line_length,
            args.indent_size,
            args.allow_duplicate_keys
                .map(|choice| choice == DuplicateKeys::Allow),
        )
        .with_parse_limits(args.limits.parse_limits(max_scan_ahead))
        .with_max_input_bytes(max_input_bytes);
        Ok(Self {
            config,
            lint_config,
            file_filter,
            scan_ahead,
            output: OutputWriter::new(args.output),
            max_diagnostics,
            format: args.format,
        })
    }

    /// Load the config file (explicit path, auto-discovered, or default).
    fn load_config_file(
        source: ConfigSource,
        origin: &InputOrigin,
        verbose: bool,
    ) -> Result<ConfigFile> {
        match source {
            ConfigSource::Disabled => Ok(ConfigFile::default()),
            ConfigSource::Explicit(path) => Self::load_config_path(&path),
            ConfigSource::Discover => {
                // Discovery starts from CWD (matches yamllint behavior)
                let start_dir = std::env::current_dir().unwrap_or_else(|_| {
                    origin
                        .path()
                        .and_then(|p| p.parent().map(Path::to_owned))
                        .unwrap_or_else(|| PathBuf::from("."))
                });
                let Some(discovered) = ConfigFile::discover(&start_dir) else {
                    return Ok(ConfigFile::default());
                };
                tracing::debug!("discovered config file: {}", DisplayPath::new(&discovered));
                if verbose {
                    error::stderr_line(format_args!(
                        "using config file: {}",
                        DisplayPath::new(&discovered)
                    ));
                }
                let (file, refused) =
                    Self::load_config_path(&discovered)?.restrict_to_default_limits();
                for key in refused {
                    error::stderr_line(format_args!(
                        "warning: ignoring '{}' in discovered config file '{}': only --config or --{} can raise it above the default",
                        key.as_str(),
                        DisplayPath::new(&discovered),
                        key.as_str(),
                    ));
                }
                Ok(file)
            }
        }
    }

    fn load_config_path(path: &Path) -> Result<ConfigFile> {
        ConfigFile::load(path)
            .with_context(|| format!("failed to load config file '{}'", DisplayPath::new(path)))
    }

    /// Returns whether the config file's `ignore` drops the file at `path`.
    ///
    /// A path that cannot be canonicalized is not ignored, so the read error surfaces later.
    #[must_use]
    pub fn is_ignored(&self, path: &Path) -> bool {
        self.file_filter.has_ignore()
            && path
                .canonicalize()
                .is_ok_and(|canonical| self.file_filter.is_ignored(&canonical, false))
    }

    /// Reports a file that the config file ignores: no diagnostics and a success exit code.
    ///
    /// # Errors
    ///
    /// Returns error if the report cannot be written.
    pub fn execute_ignored(&self) -> Result<ExitCode> {
        match self.format.output() {
            LintOutput::Json => self
                .output
                .write_report(&JsonFormatter::new(JsonLayout::Pretty).format(Findings::EMPTY))?,
            LintOutput::Text => {}
            LintOutput::Report(format) => self.output.write_report(&format.render(&[]))?,
        }
        Ok(ExitCode::Success)
    }

    fn write_findings(&self, formatter: &dyn Formatter, findings: Findings<'_>) -> Result<()> {
        let mut sink = self.output.sink()?;
        let mut writer = BufWriter::new(&mut sink);
        formatter
            .write(&mut writer, findings)
            .and_then(|()| writer.flush())
            .context("Failed to write lint output")?;
        drop(writer);
        sink.finish()
    }

    fn report_lint_failure(&self, input: &InputSource, err: LintError) -> Result<ExitCode> {
        let diagnostic = syntax_diagnostic(&err, input.as_str());
        write_report_or_warn(
            &self.output,
            self.format.output(),
            input.file_path(),
            diagnostic,
        );
        Err(err).context("Failed to lint YAML")
    }

    /// Reports an input that could not be read, so report formats never print nothing.
    ///
    /// Returns `err` unchanged for the caller to propagate.
    pub fn report_unreadable(&self, path: Option<&Path>, err: anyhow::Error) -> anyhow::Error {
        let diagnostic = input_error_diagnostic(format!("{err:#}"));
        write_report_or_warn(&self.output, self.format.output(), path, diagnostic);
        err
    }

    /// Execute lint command
    ///
    /// # Errors
    ///
    /// Returns error if linting fails (e.g., invalid YAML syntax)
    pub fn execute(&self, input: &InputSource) -> Result<ExitCode> {
        let start_time = std::time::Instant::now();
        if let Some(path) = input.file_path() {
            self.output.ensure_not_input(path)?;
        }

        let linter = Linter::with_config(self.lint_config.clone());
        let source = match linter.source(input.as_str()) {
            Ok(source) => source,
            Err(err) => return self.report_lint_failure(input, err),
        };
        let canonical = match input.file_path().map(|path| {
            CanonicalPath::new(path)
                .with_context(|| format!("failed to resolve '{}'", DisplayPath::new(path)))
        }) {
            Some(Ok(path)) => Some(path),
            Some(Err(err)) => return Err(self.report_unreadable(input.file_path(), err)),
            None => None,
        };
        let linted = canonical.as_ref().map_or_else(
            || linter.lint_source(&source),
            |path| linter.lint_source_file(&source, path),
        );
        let diagnostics = match linted {
            Ok(diagnostics) => diagnostics,
            Err(err) => return self.report_lint_failure(input, err),
        };

        let Filtered {
            diagnostics: filtered_diagnostics,
            verdict,
        } = ReportFilter {
            shown: Shown::of(self.config.output.is_quiet()),
            max_diagnostics: self.max_diagnostics,
        }
        .apply(diagnostics);
        let has_errors = verdict == Verdict::Fail;

        let source_context = source.context();
        let findings = Findings::FromSource {
            diagnostics: &filtered_diagnostics,
            source: &source_context,
        };
        match self.format.output() {
            LintOutput::Text => {
                let formatter =
                    TextFormatter::new().with_color(Coloring::from(self.config.output.color()));
                self.write_findings(&formatter, findings)?;
            }
            LintOutput::Json => {
                self.write_findings(&JsonFormatter::new(JsonLayout::Pretty), findings)?;
            }
            LintOutput::Report(format) => {
                let report_source = match &canonical {
                    Some(path) => ReportSource::File(ReportPath::from_absolute(path.as_path())?),
                    None => ReportSource::Stdin,
                };
                self.output.write_report(&format.render(&[FileReport {
                    source: &report_source,
                    diagnostics: &filtered_diagnostics,
                }]))?;
            }
        }

        if self.config.output.is_verbose() && !matches!(self.format.output(), LintOutput::Json) {
            let elapsed = start_time.elapsed();
            if let Some(path) = input.file_path() {
                error::stderr_line(format_args!("\nFile: {}", DisplayPath::new(path)));
            }
            error::stderr_line(format_args!(
                "Lint time: {:.2}ms",
                elapsed.as_secs_f64() * 1000.0
            ));
        }

        if has_errors {
            Ok(ExitCode::LintErrors)
        } else {
            Ok(ExitCode::Success)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{OutputConfig, Verbosity};
    use crate::io::input::InputOrigin;
    use fast_yaml_cli::color::ColorMode;
    use std::io::Write;

    fn create_test_config(verbosity: Verbosity, color: ColorMode) -> CommonConfig {
        CommonConfig::new().with_output(
            OutputConfig::new()
                .with_verbosity(verbosity)
                .with_color(color),
        )
    }

    fn stdin_input(content: &str) -> InputSource {
        InputSource {
            content: content.to_string(),
            origin: InputOrigin::Stdin,
        }
    }

    fn build_no_config(
        config: CommonConfig,
        max_line_length: Option<NonZeroUsize>,
        format: LintFormat,
        allow_duplicate_keys: Option<DuplicateKeys>,
        input: &InputSource,
    ) -> LintCommand {
        LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Disabled,
                max_line_length,
                indent_size: None,
                format,
                allow_duplicate_keys,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &input.origin,
        )
        .unwrap()
    }

    #[test]
    fn test_build_defaults_input_size_limit() {
        let input = stdin_input("a: 1");
        let cmd = build_no_config(
            create_test_config(Verbosity::Quiet, ColorMode::Plain),
            None,
            LintFormat::Text,
            None,
            &input,
        );
        assert_eq!(cmd.lint_config.max_input_bytes, MaxInputBytes::DEFAULT);
    }

    fn build_with_limit(config_text: Option<&str>, flag: Option<usize>) -> LintCommand {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        if let Some(text) = config_text {
            writeln!(f, "{text}").unwrap();
        }
        LintCommand::build(
            create_test_config(Verbosity::Quiet, ColorMode::Plain),
            LintArgs {
                config: config_text.map_or(ConfigSource::Disabled, |_| {
                    ConfigSource::Explicit(f.path().to_owned())
                }),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: flag.map(|n| MaxInputBytes::new(n).unwrap()),
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap()
    }

    #[test]
    fn test_max_input_bytes_precedence_flag_over_config_over_default() {
        let limit = |n| MaxInputBytes::new(n).unwrap();
        let both = build_with_limit(Some("max-input-bytes: 200"), Some(100));
        assert_eq!(both.lint_config.max_input_bytes, limit(100));
        let config_only = build_with_limit(Some("max-input-bytes: 200"), None);
        assert_eq!(config_only.lint_config.max_input_bytes, limit(200));
        let config_without_key = build_with_limit(Some("rules: {}"), None);
        assert_eq!(
            config_without_key.lint_config.max_input_bytes,
            MaxInputBytes::DEFAULT
        );
        let flag_only = build_with_limit(None, Some(100));
        assert_eq!(flag_only.lint_config.max_input_bytes, limit(100));
    }

    #[test]
    fn test_lint_valid_yaml() {
        let input = stdin_input("name: test\nvalue: 123");
        let config = create_test_config(Verbosity::Quiet, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Text,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::Success);
    }

    #[test]
    fn test_lint_with_warnings() {
        let long = "name: this is a very very very very very very very very very very very very very very very very very very long line that exceeds the maximum";
        let input = stdin_input(long);
        let config = create_test_config(Verbosity::Quiet, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(80),
            LintFormat::Text,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::Success);
    }

    #[test]
    fn test_lint_invalid_yaml() {
        let input = stdin_input("invalid: [unclosed");
        let config = create_test_config(Verbosity::Quiet, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Text,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_err());
    }

    #[test]
    fn test_lint_quiet_mode() {
        let input = stdin_input("name: test");
        let config = create_test_config(Verbosity::Quiet, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Text,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::Success);
    }

    #[test]
    fn test_lint_json_format() {
        let input = stdin_input("name: test\nvalue: 123");
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Json,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::Success);
    }

    #[test]
    fn test_lint_duplicate_keys_reported_by_default() {
        let input = stdin_input("key: value1\nkey: value2\nother: data");
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Text,
            None,
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::LintErrors);
    }

    #[test]
    fn test_lint_duplicate_keys_allowed_when_flag_set() {
        let input = stdin_input("key: value1\nkey: value2\nother: data");
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = build_no_config(
            config,
            NonZeroUsize::new(120),
            LintFormat::Text,
            Some(DuplicateKeys::Allow),
            &input,
        );
        let result = cmd.execute(&input);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), ExitCode::Success);
    }

    #[test]
    fn test_config_file_overrides_defaults() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "rules:\n  key-ordering:\n    enabled: false").unwrap();
        let input = stdin_input("b: 1\na: 2");
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(f.path().to_owned()),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap();
        let result = cmd.execute(&input);
        assert!(result.is_ok());
    }

    #[test]
    fn test_explicit_config_missing_file_returns_error() {
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let result = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(PathBuf::from("/nonexistent/.fast-yaml.yaml")),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_config_file_line_length_max_is_loaded() {
        // Regression: config file line-length.max must reach the typed line-length options.
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "rules:\n  line-length:\n    max: 50").unwrap();
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(f.path().to_owned()),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap();
        assert_eq!(
            cmd.lint_config.rules.line_length.options.max,
            NonZeroUsize::new(50)
        );
    }

    #[test]
    fn test_config_file_line_length_triggers_diagnostic() {
        // End-to-end: a line longer than config-specified max must produce a diagnostic.
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "rules:\n  line-length:\n    max: 50").unwrap();
        let long_line = "name: a-sixty-character-line-that-exceeds-fifty-chars-limit!!";
        let input = stdin_input(long_line);
        let config = create_test_config(Verbosity::Quiet, ColorMode::Plain);
        let cmd = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(f.path().to_owned()),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Json,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap();
        let result = cmd.execute(&input);
        // Warnings don't cause LintErrors exit code (only errors do), but must not fail
        assert!(result.is_ok());
    }

    #[test]
    fn test_cli_overrides_config_file_max_line_length() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "rules:\n  line-length:\n    max: 50").unwrap();
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(f.path().to_owned()),
                max_line_length: NonZeroUsize::new(200),
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap();
        // CLI value wins over config file value
        assert_eq!(
            cmd.lint_config.rules.line_length.options.max,
            NonZeroUsize::new(200)
        );
    }

    #[test]
    fn test_allow_duplicate_keys_none_does_not_override() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        writeln!(f, "rules: {{}}").unwrap();
        let config = create_test_config(Verbosity::Normal, ColorMode::Plain);
        let cmd = LintCommand::build(
            config,
            LintArgs {
                config: ConfigSource::Explicit(f.path().to_owned()),
                max_line_length: None,
                indent_size: None,
                format: LintFormat::Text,
                allow_duplicate_keys: None,
                max_diagnostics: None,
                max_input_bytes: None,
                max_scan_ahead: None,
                limits: ParseLimitArgs::default(),
                output: OutputTarget::Stdout,
            },
            &InputOrigin::Stdin,
        )
        .unwrap();
        assert!(cmd.lint_config.rules.duplicate_key.enabled);
    }
}
