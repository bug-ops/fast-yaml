//! Rule to check empty lines.

use super::RuleId;
use crate::DiagnosticSink;
use crate::OneBased;
use crate::config::RuleName;
use serde::{Deserialize, Serialize};

use crate::config::{Limit, RuleOptions};
use crate::context::source_lines;
use crate::source::offset::ByteOffset;
use crate::{Finding, LintConfig, LintContext, Severity, Span};

/// Offers to delete the lines of `run`, which ends at byte `end`, that are past `limit`.
fn removing_excess(
    finding: Finding,
    context: &LintContext,
    run: &[(usize, &str)],
    limit: Limit,
    end: usize,
) -> Finding {
    let Limit::Max(keep) = limit else {
        return finding;
    };
    let Some(&(from, _)) = usize::try_from(keep).ok().and_then(|keep| run.get(keep)) else {
        return finding;
    };
    let edit = context
        .source_context()
        .span_at(ByteOffset::new(from), end - from);
    let message = "remove the extra empty lines";
    if context.in_scalar_content(edit) {
        finding.with_suggestion(message, edit, None)
    } else {
        finding.with_fix(message, edit, None)
    }
}

/// Linting rule for empty lines.
///
/// Limits consecutive empty lines in YAML documents:
/// - `max`: Maximum consecutive empty lines anywhere
/// - `max-start`: Maximum empty lines at document start
/// - `max-end`: Maximum empty lines at document end
///
/// Configuration options:
/// - `max`: integer (default: 2)
/// - `max-start`: integer (default: 0)
/// - `max-end`: integer (default: 0)
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{rules::EmptyLinesRule, rules::SourceRule, LintConfig};
/// use fast_yaml_core::Parser;
///
/// let rule = EmptyLinesRule;
/// let yaml = "key: value\n\nanother: value";
///
/// let config = LintConfig::default();
/// let diagnostics = rule.diagnose(&fast_yaml_linter::LintContext::new(yaml), &config);
/// assert!(diagnostics.is_empty());
/// ```
pub struct EmptyLinesRule;

/// Options of the empty-lines rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", default)]
pub struct EmptyLinesOptions {
    /// Maximum consecutive empty lines inside the document.
    pub max: Limit,
    /// Maximum empty lines at the start of the document.
    pub max_start: Limit,
    /// Maximum empty lines at the end of the document.
    pub max_end: Limit,
}

impl Default for EmptyLinesOptions {
    fn default() -> Self {
        Self {
            max: Limit::Max(2),
            max_start: Limit::Max(0),
            max_end: Limit::Max(0),
        }
    }
}

impl RuleOptions for EmptyLinesOptions {}

impl super::LintRule for EmptyLinesRule {
    fn id(&self) -> RuleId<'_> {
        RuleId::BuiltIn(RuleName::EmptyLines)
    }

    fn default_severity(&self) -> Severity {
        Severity::Info
    }
}

impl super::SourceRule for EmptyLinesRule {
    fn check_into(
        &self,
        context: &LintContext,
        config: &LintConfig,
        sink: &mut DiagnosticSink<'_>,
    ) {
        let source = context.source();
        let options = &config.rules.empty_lines.options;
        let (max, max_start, max_end) = (options.max, options.max_start, options.max_end);

        let lines: Vec<(usize, &str)> = source_lines(source).collect();

        if lines.is_empty() {
            return;
        }
        let source_context = context.source_context();

        // Track consecutive empty lines
        let mut empty_count = 0;
        let mut empty_start_line = OneBased::FIRST;

        for (idx, (offset, line)) in lines.iter().enumerate() {
            let line_num = OneBased::from_index(idx);

            if line.trim().is_empty() {
                if empty_count == 0 {
                    empty_start_line = line_num;
                }
                empty_count += 1;
            } else {
                // Check if we exceeded limits
                if empty_count > 0 {
                    let limit = if empty_start_line == OneBased::FIRST {
                        max_start
                    } else {
                        max
                    };

                    if limit.exceeded_by(empty_count) {
                        let location =
                            source_context.location_at(source_context.line_start(empty_start_line));
                        let span = Span::new(location, location);

                        let position = if empty_start_line == OneBased::FIRST {
                            "at document start"
                        } else {
                            "in document"
                        };

                        let finding = Finding::new(
                            format!(
                                "too many consecutive empty lines {position} (expected at most {limit}, found {empty_count})"
                            ),
                            span,
                        );
                        sink.push(removing_excess(
                            finding,
                            context,
                            lines.get(empty_start_line.index()..idx).unwrap_or_default(),
                            limit,
                            *offset,
                        ));
                    }

                    empty_count = 0;
                }
            }
        }

        // Check trailing empty lines at end
        if empty_count > 0 && max_end.exceeded_by(empty_count) {
            let location = source_context.location_at(source_context.line_start(empty_start_line));
            let span = Span::new(location, location);

            let finding = Finding::new(
                format!(
                    "too many consecutive empty lines at document end (expected at most {max_end}, found {empty_count})"
                ),
                span,
            );
            sink.push(removing_excess(
                finding,
                context,
                lines.get(empty_start_line.index()..).unwrap_or_default(),
                max_end,
                source.len(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{RuleName, test_support::config_with_rule},
        rules::SourceRule,
    };

    #[test]
    fn test_empty_lines_valid() {
        let yaml = "key: value\n\nanother: value";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_too_many() {
        let yaml = "key: value\n\n\n\nanother: value";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert!(
            diagnostics[0]
                .message
                .contains("too many consecutive empty lines")
        );
    }

    #[test]
    fn test_empty_lines_custom_max() {
        let yaml = "key: value\n\n\n\nanother: value";

        let rule = EmptyLinesRule;
        let config = config_with_rule(RuleName::EmptyLines, "{max: 5}");

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_at_start() {
        let yaml = "\n\nkey: value";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("at document start"));
    }

    #[test]
    fn test_empty_lines_at_start_allowed() {
        let yaml = "\n\nkey: value";

        let rule = EmptyLinesRule;
        let config = config_with_rule(RuleName::EmptyLines, "{max-start: 2}");

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_at_end() {
        let yaml = "key: value\n\n\n";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("at document end"));
    }

    #[test]
    fn test_empty_lines_at_end_allowed() {
        let yaml = "key: value\n\n\n";

        let rule = EmptyLinesRule;
        let config = config_with_rule(RuleName::EmptyLines, "{max-end: 3}");

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_no_empty() {
        let yaml = "key: value\nanother: value";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_single_empty() {
        let yaml = "key: value\n\nanother: value";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_max_zero() {
        let yaml = "key: value\n\nanother: value";

        let rule = EmptyLinesRule;
        let config = config_with_rule(RuleName::EmptyLines, "{max: 0}");

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
    }

    #[test]
    fn test_empty_lines_multiple_blocks() {
        let yaml = "key1: value1\n\n\n\nkey2: value2\n\n\n\nkey3: value3";

        let rule = EmptyLinesRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        // Should report 2 violations (two blocks with 3 empty lines each)
        assert_eq!(diagnostics.len(), 2);
    }
}
