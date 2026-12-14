use std::time::Duration;

use anyhow::{Context, Result};
use fast_yaml_core::fs::DisplayPath;
use fast_yaml_core::{Emitter, NormalizedInput};
use fast_yaml_parallel::markdown::{MarkdownFiles, format_embedded};
use fast_yaml_parallel::{CommentPolicy, Error as ParallelError};

use crate::config::{CommonConfig, FormatterConfig};
use crate::error::ExitCode;
use crate::io::{InputOrigin, InputSource, OutputWriter, WriteTarget};
use crate::reporter::{BatchStats, ReportEvent, Reporter};

/// Renders a batch error for the CLI.
///
/// The reporter already prefixes the file path, so format errors omit it.
pub fn error_message(error: &ParallelError) -> String {
    match error {
        ParallelError::Format { source, .. } => source.to_string(),
        ParallelError::Markdown { source, .. } => source.to_string(),
        _ => error.to_string(),
    }
}

/// Whether formatting altered the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatStatus {
    /// The formatted output differs from the input.
    Changed,
    /// The input is already formatted.
    Unchanged,
}

/// How the formatted output leaves the command.
#[derive(Debug)]
pub enum WriteMode {
    /// Write the formatted YAML to the destination
    Emit(OutputWriter),
    /// Never write; report a summary and signal changes through the exit code
    DryRun,
}

/// Whether `fy format` may write its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Write to the destination the write flags name.
    Write,
    /// `--dry-run`: report only.
    DryRun,
}

/// What the user asked `fy format` to do with the result, resolved once from the CLI flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditIntent {
    /// `--dry-run`: report only, never write
    Preview,
    /// Write to the destination the write flags name
    Write(WriteTarget),
}

impl EditIntent {
    /// Resolves the flags; `--dry-run` wins over `-i`.
    #[must_use]
    pub fn resolve(run: RunMode, target: WriteTarget) -> Self {
        match run {
            RunMode::DryRun => Self::Preview,
            RunMode::Write => Self::Write(target),
        }
    }
}

impl WriteMode {
    /// Picks [`WriteMode::DryRun`] for a preview, otherwise builds the output writer.
    ///
    /// # Errors
    ///
    /// Returns an error if the intent writes in place and `origin` is not a file.
    pub fn new(intent: EditIntent, origin: &InputOrigin) -> Result<Self> {
        match intent {
            EditIntent::Preview => Ok(Self::DryRun),
            EditIntent::Write(target) => Ok(Self::Emit(OutputWriter::for_write(target, origin)?)),
        }
    }
}

/// Format command implementation
pub struct FormatCommand {
    config: CommonConfig,
    format_config: FormatterConfig,
    comments: CommentPolicy,
    markdown: MarkdownFiles,
}

impl FormatCommand {
    pub const fn new(
        config: CommonConfig,
        format_config: FormatterConfig,
        comments: CommentPolicy,
    ) -> Self {
        Self {
            config,
            format_config,
            comments,
            markdown: MarkdownFiles::AsYaml,
        }
    }

    /// Sets how Markdown files, and stdin, are read.
    #[must_use]
    pub const fn with_markdown(mut self, markdown: MarkdownFiles) -> Self {
        self.markdown = markdown;
        self
    }

    /// Formats the input and either writes it or, in dry-run mode, reports the summary.
    ///
    /// Dry-run exits with [`ExitCode::WouldChange`] when formatting would alter the input.
    pub fn run(&self, input: &InputSource, mode: &WriteMode) -> Result<ExitCode> {
        let (formatted, status) = self.format(input)?;

        match mode {
            WriteMode::Emit(output) => {
                let rewrites_unchanged_input = status == FormatStatus::Unchanged
                    && input.file_path().is_some_and(|path| output.targets(path));
                if !rewrites_unchanged_input {
                    output.write(&formatted)?;
                }
                Ok(ExitCode::Success)
            }
            WriteMode::DryRun => {
                let changed = status == FormatStatus::Changed;
                Reporter::new(self.config.output.clone()).report(ReportEvent::BatchSummary(
                    BatchStats {
                        total: 1,
                        formatted: 0,
                        unchanged: usize::from(!changed),
                        would_change: usize::from(changed),
                        failed: 0,
                        duration: Duration::ZERO,
                    },
                ))?;

                Ok(if changed {
                    ExitCode::WouldChange
                } else {
                    ExitCode::Success
                })
            }
        }
    }

    fn format(&self, input: &InputSource) -> Result<(String, FormatStatus)> {
        let emitter_config = self
            .format_config
            .with_file_style(&input.origin, self.config.output.is_verbose())?
            .to_emitter_config()
            .with_comments(self.comments);
        let format = |text: &str| {
            let normalized = NormalizedInput::new(text)?;
            Emitter::format_normalized(&normalized, &emitter_config)
        };
        let embedded = input.file_path().map_or_else(
            || self.markdown == MarkdownFiles::Embedded,
            |path| self.markdown.embeds(path),
        );
        let formatted = if embedded {
            format_embedded(input.as_str(), format).with_context(|| {
                input.file_path().map_or_else(
                    || "Failed to format YAML".to_string(),
                    |path| format!("Failed to format '{}'", DisplayPath::new(path)),
                )
            })?
        } else {
            format(input.as_str()).context("Failed to format YAML")?
        };

        let status = if formatted == input.as_str() {
            FormatStatus::Unchanged
        } else {
            FormatStatus::Changed
        };
        Ok((formatted, status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FormatterConfig;
    use crate::io::OutputTarget;
    use crate::io::input::InputOrigin;
    use fast_yaml_core::Indent;
    use tempfile::NamedTempFile;

    fn make_cmd(comments: CommentPolicy) -> FormatCommand {
        FormatCommand::new(CommonConfig::new(), FormatterConfig::new(), comments)
    }

    #[test]
    fn test_format_simple_yaml() {
        let input = InputSource {
            content: "name:    test\nvalue:   123".to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_file = NamedTempFile::new().unwrap();
        let output = OutputWriter::new(OutputTarget::File(temp_file.path().to_path_buf()));

        assert!(
            make_cmd(CommentPolicy::Keep)
                .run(&input, &WriteMode::Emit(output))
                .is_ok()
        );

        let formatted = std::fs::read_to_string(temp_file.path()).unwrap();
        assert!(formatted.contains("name:"));
        assert!(formatted.contains("value:"));
    }

    #[test]
    fn test_format_invalid_yaml() {
        let input = InputSource {
            content: "invalid: [".to_string(),
            origin: InputOrigin::Stdin,
        };
        let output = OutputWriter::stdout();
        assert!(
            make_cmd(CommentPolicy::Keep)
                .run(&input, &WriteMode::Emit(output))
                .is_err()
        );
    }

    #[test]
    fn test_format_with_custom_indent() {
        let input = InputSource {
            content: "parent:\n  child: value".to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_file = NamedTempFile::new().unwrap();
        let output = OutputWriter::new(OutputTarget::File(temp_file.path().to_path_buf()));

        let format_config = FormatterConfig::new().with_indent(Indent::new(4).unwrap());
        assert!(
            FormatCommand::new(CommonConfig::new(), format_config, CommentPolicy::Keep)
                .run(&input, &WriteMode::Emit(output))
                .is_ok()
        );

        let formatted = std::fs::read_to_string(temp_file.path()).unwrap();
        assert!(formatted.contains("parent:"));
    }

    #[test]
    fn test_format_keeps_or_strips_comments() {
        let input = InputSource {
            content: "# top-level comment\nname: test".to_string(),
            origin: InputOrigin::Stdin,
        };
        let temp_file = NamedTempFile::new().unwrap();
        for (policy, expected) in [
            (CommentPolicy::Keep, "# top-level comment\nname: test\n"),
            (CommentPolicy::Strip, "name: test\n"),
        ] {
            let output = OutputWriter::new(OutputTarget::File(temp_file.path().to_path_buf()));
            make_cmd(policy)
                .run(&input, &WriteMode::Emit(output))
                .unwrap();
            assert_eq!(std::fs::read_to_string(temp_file.path()).unwrap(), expected);
        }
    }
}
