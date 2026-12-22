//! Linting of the YAML blocks of a Markdown file, reported in the coordinates of the file.
//!
//! Every block is linted as a source of its own: the document marker rules and the schema rule
//! are off, an inline directive reaches only its block, and a syntax error in one block leaves
//! the others linted.

use fast_yaml_linter::config::{MaxDiagnostics, RuleName};
use fast_yaml_linter::formatter::syntax_diagnostic;
use fast_yaml_linter::{
    Diagnostic, DiagnosticBuilder, DiagnosticCode, LintConfig, LintError, LintSource, Location,
    OneBased, Severity, Span,
};
use fast_yaml_parallel::markdown::{EmbeddedYaml, Position, embedded_yaml};

use crate::error::RaiseHint;

/// The configuration a block is linted with: `config` without the rules that judge a whole file.
///
/// # Examples
///
/// ```
/// use fast_yaml_cli::markdown::block_config;
/// use fast_yaml_linter::{LintConfig, Linter};
///
/// let linter = Linter::with_config(block_config(&LintConfig::default()));
/// assert!(linter.lint("a: 1\n")?.is_empty());
/// # Ok::<(), fast_yaml_linter::LintError>(())
/// ```
#[must_use]
pub fn block_config(config: &LintConfig) -> LintConfig {
    let mut config = config
        .clone()
        .with_disabled_rule(RuleName::DocumentStart)
        .with_disabled_rule(RuleName::DocumentEnd);
    config.schema = None;
    config
}

/// Lints every YAML block of `markdown` with `lint_block`, keeping at most `limit` diagnostics
/// of the whole file followed by one summary of the rest.
///
/// # Errors
///
/// Returns the first error of `lint_block` that is not a parse error; parse errors become
/// `syntax` diagnostics of their block, which name the option that raises an exceeded limit.
///
/// # Examples
///
/// ```
/// use fast_yaml_cli::markdown::{block_config, lint_blocks};
/// use fast_yaml_linter::config::MaxDiagnostics;
/// use fast_yaml_linter::{LintConfig, Linter};
///
/// let linter = Linter::with_config(block_config(&LintConfig::default()));
/// let found = lint_blocks("# T\n\n```yaml\na: 1\na: 2\n```\n", MaxDiagnostics::DEFAULT, |source| {
///     linter.lint_source(source)
/// })?;
/// assert_eq!(found[0].span.start.line().get(), 5);
/// # Ok::<(), fast_yaml_linter::LintError>(())
/// ```
pub fn lint_blocks(
    markdown: &str,
    limit: MaxDiagnostics,
    mut lint_block: impl FnMut(&LintSource<'_>) -> Result<Vec<Diagnostic>, LintError>,
) -> Result<Vec<Diagnostic>, LintError> {
    let mut report = Capped::new(limit);
    for block in embedded_yaml(markdown) {
        let linted = LintSource::new(block.text()).and_then(|source| {
            let first_line = OneBased::new(block.first_line()).unwrap_or(OneBased::FIRST);
            lint_block(&source.starting_at_line(first_line))
        });
        let diagnostics = match linted {
            Ok(diagnostics) => diagnostics,
            Err(error @ LintError::ParseError(_)) => vec![block_failure(&error, block.text())],
            Err(error) => return Err(error),
        };
        for diagnostic in diagnostics {
            report.push(relocate(diagnostic, &block));
        }
    }
    Ok(report.finish())
}

/// The `syntax` diagnostic of a block that did not parse. A limit is reported here instead of
/// failing the run, so the diagnostic has to name the option that raises it.
fn block_failure(error: &LintError, text: &str) -> Diagnostic {
    let mut diagnostic = syntax_diagnostic(error, text);
    if let Some(hint) = RaiseHint::of_lint(error) {
        diagnostic.message = format!("{} ({hint})", diagnostic.message).into();
    }
    diagnostic
}

fn location(at: Location, block: &EmbeddedYaml) -> Location {
    let moved = block.file_position(Position {
        line: at.line().get(),
        column: at.column().get(),
        offset: at.offset(),
    });
    Location::try_new(moved.line, moved.column, moved.offset).unwrap_or(at)
}

fn span(span: Span, block: &EmbeddedYaml) -> Span {
    Span::new(location(span.start, block), location(span.end, block))
}

fn relocate(mut diagnostic: Diagnostic, block: &EmbeddedYaml) -> Diagnostic {
    diagnostic.span = span(diagnostic.span, block);
    for suggestion in &mut diagnostic.suggestions {
        suggestion.span = span(suggestion.span, block);
    }
    diagnostic
}

/// The diagnostics of one file under its cap.
struct Capped {
    limit: MaxDiagnostics,
    kept: Vec<Diagnostic>,
    /// The highest severity left out and where the first one left out starts.
    omitted: Option<(Severity, Span)>,
}

impl Capped {
    const fn new(limit: MaxDiagnostics) -> Self {
        Self {
            limit,
            kept: Vec::new(),
            omitted: None,
        }
    }

    fn push(&mut self, diagnostic: Diagnostic) {
        if !diagnostic.is_limit_summary() && self.kept.len() < self.limit.get() {
            self.kept.push(diagnostic);
            return;
        }
        let (severity, first) = self
            .omitted
            .unwrap_or((diagnostic.severity, diagnostic.span));
        self.omitted = Some((severity.max(diagnostic.severity), first));
    }

    fn finish(mut self) -> Vec<Diagnostic> {
        if let Some((severity, at)) = self.omitted {
            let message = format!(
                "output truncated: more diagnostics not shown; limit is {} per file",
                self.limit
            );
            self.kept.push(
                DiagnosticBuilder::new(DiagnosticCode::DiagnosticLimit, severity, message, at)
                    .build_without_excerpt(),
            );
        }
        self.kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_yaml_linter::Linter;

    #[test]
    fn the_cap_covers_the_whole_file() {
        let linter = Linter::with_config(block_config(&LintConfig::new()));
        let markdown = "```yaml\na: 1\na: 2\n```\n\n```yaml\nb: 1\nb: 2\n```\n";
        let limit = "1".parse().unwrap();
        let found = lint_blocks(markdown, limit, |source| linter.lint_source(source)).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].span.start.line().get(), 3);
        assert!(found[1].is_limit_summary());
        assert_eq!(found[1].severity, Severity::Error);
    }
}
