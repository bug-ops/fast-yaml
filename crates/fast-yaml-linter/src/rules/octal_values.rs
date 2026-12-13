//! Rule to check octal value representations.

use super::RuleId;
use crate::DiagnosticSink;
use crate::config::RuleName;
use fast_yaml_core::ScalarStyle;
use serde::{Deserialize, Serialize};

use crate::config::RuleOptions;
use crate::nodes::{Node, TagKind};
use crate::{Finding, LintConfig, LintContext, Severity};

/// Linting rule for octal values.
///
/// Forbids unquoted octal numbers to prevent ambiguity:
/// - Implicit octal: `010` (YAML 1.1 style, leading zero)
/// - Explicit octal: `0o10` (YAML 1.2 style, 0o prefix)
///
/// Configuration options:
/// - `forbid-implicit-octal`: bool (default: true)
/// - `forbid-explicit-octal`: bool (default: true)
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{rules::OctalValuesRule, rules::SourceRule, LintConfig};
/// use fast_yaml_core::Parser;
///
/// let rule = OctalValuesRule;
/// let yaml = "code: '010'";  // Quoted, so valid
///
/// let config = LintConfig::default();
/// let diagnostics = rule.diagnose(&fast_yaml_linter::LintContext::new(yaml), &config);
/// assert!(diagnostics.is_empty());
/// ```
pub struct OctalValuesRule;

/// Options of the octal-values rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", default)]
pub struct OctalValuesOptions {
    /// Flag implicit octals such as `0755`.
    pub forbid_implicit_octal: bool,
    /// Flag explicit octals such as `0o755`.
    pub forbid_explicit_octal: bool,
}

impl Default for OctalValuesOptions {
    fn default() -> Self {
        Self {
            forbid_implicit_octal: true,
            forbid_explicit_octal: true,
        }
    }
}

impl RuleOptions for OctalValuesOptions {}

impl super::LintRule for OctalValuesRule {
    fn id(&self) -> RuleId<'_> {
        RuleId::BuiltIn(RuleName::OctalValues)
    }

    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
}

impl super::SourceRule for OctalValuesRule {
    fn check_into(
        &self,
        context: &LintContext,
        config: &LintConfig,
        sink: &mut DiagnosticSink<'_>,
    ) {
        let options = &config.rules.octal_values.options;
        if !options.forbid_implicit_octal && !options.forbid_explicit_octal {
            return;
        }

        let source_context = context.source_context();
        let index = context.nodes();
        for node in index.nodes() {
            let Node::Scalar(scalar) = node else {
                continue;
            };
            if scalar.tag != TagKind::None || scalar.style != ScalarStyle::Plain {
                continue;
            }
            let text = index.text(scalar);
            let message = match OctalKind::of(text) {
                Some(OctalKind::Implicit) if options.forbid_implicit_octal => format!(
                    "found implicit octal value '{text}' (use quoted string or explicit '0o' prefix)"
                ),
                Some(OctalKind::Explicit) if options.forbid_explicit_octal => format!(
                    "found explicit octal value '{text}' (use quoted string to avoid ambiguity)"
                ),
                _ => continue,
            };
            sink.push(Finding::new(
                message,
                source_context.span_of_bytes(scalar.range),
            ));
        }
    }
}

/// The octal spelling of a plain scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OctalKind {
    /// A leading zero, as in `0755` (YAML 1.1).
    Implicit,
    /// The `0o` prefix, as in `0o755` (YAML 1.2).
    Explicit,
}

impl OctalKind {
    fn of(text: &str) -> Option<Self> {
        let rest = text.strip_prefix('0')?;
        let (kind, digits) = rest
            .strip_prefix('o')
            .map_or((Self::Implicit, rest), |digits| (Self::Explicit, digits));
        (!digits.is_empty() && digits.bytes().all(|b| matches!(b, b'0'..=b'7'))).then_some(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{RuleName, test_support::config_with_rule},
        rules::SourceRule,
    };
    use fast_yaml_core::Parser;

    #[test]
    fn test_octal_values_quoted_valid() {
        let yaml = "code: '010'";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_implicit_octal() {
        let yaml = "code: 010";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("implicit octal"));
    }

    #[test]
    fn test_octal_values_explicit_octal() {
        let yaml = "code: 0o10";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("explicit octal"));
    }

    #[test]
    fn test_octal_values_allow_implicit() {
        let yaml = "code: 010";

        let rule = OctalValuesRule;
        let config = config_with_rule(RuleName::OctalValues, "{forbid-implicit-octal: false}");

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_allow_explicit() {
        let yaml = "code: 0o10";

        let rule = OctalValuesRule;
        let config = config_with_rule(RuleName::OctalValues, "{forbid-explicit-octal: false}");

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_one_disabled_kind_keeps_the_other() {
        for (option, reported) in [
            (
                "{forbid-implicit-octal: false}",
                "explicit octal value '0o10'",
            ),
            (
                "{forbid-explicit-octal: false}",
                "implicit octal value '010'",
            ),
        ] {
            let config = config_with_rule(RuleName::OctalValues, option);
            let lint_context = LintContext::new("a: 010\nb: 0o10\n");
            let diagnostics = OctalValuesRule.diagnose(&lint_context, &config);
            assert_eq!(diagnostics.len(), 1, "{option}: {diagnostics:?}");
            assert!(diagnostics[0].message.contains(reported), "{option}");
        }
    }

    #[test]
    fn test_octal_values_decimal_valid() {
        let yaml = "code: 10";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_hex_valid() {
        let yaml = "code: 0x10";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_zero_valid() {
        let yaml = "code: 0";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_invalid_octal_digits() {
        let yaml = "code: 089";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        // 089 is not valid octal (8 and 9 are not octal digits), so should be allowed
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_list_item() {
        let yaml = "items:\n  - 010";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("implicit octal"));
    }

    #[test]
    fn test_octal_values_with_comment() {
        let yaml = "code: 010  # This is a comment";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("implicit octal"));
    }

    #[test]
    fn test_octal_values_multiple() {
        let yaml = "code1: 010\ncode2: 0o20";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert_eq!(diagnostics.len(), 2);
    }

    // Regression tests for issue #176: false positive on octal patterns in comments.

    #[test]
    fn test_octal_values_no_false_positive_in_comment_line() {
        // A pure comment line containing 0o755 must not trigger a diagnostic.
        let yaml = "# permissions: 0o755 is octal\nmode: 7";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert!(
            diagnostics.is_empty(),
            "expected no diagnostics for octal pattern in comment line, got: {diagnostics:?}"
        );
    }

    #[test]
    fn test_octal_values_no_false_positive_in_inline_comment() {
        // An inline comment after a valid value must not trigger a diagnostic.
        let yaml = "mode: 7 # was 0o755 before";

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert!(
            diagnostics.is_empty(),
            "expected no diagnostics for octal pattern in inline comment, got: {diagnostics:?}"
        );
    }

    // Regression tests for issue #177: diagnostic position must point to the value, not the key.

    #[test]
    fn test_octal_values_explicit_correct_position() {
        // "mode: 0o755" — the value '0o755' starts at column 7 (1-indexed), offset 6.
        let yaml = "mode: 0o755";
        let _value = Parser::parse_str(yaml).unwrap().unwrap();

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert!(!diagnostics.is_empty(), "expected a diagnostic for 0o755");
        let span = diagnostics[0].span;
        assert_eq!(
            span.start.column().get(),
            7,
            "expected column 7 for octal value, got {}",
            span.start.column().get()
        );
        assert_eq!(
            span.start.offset(),
            6,
            "expected offset 6 for octal value, got {}",
            span.start.offset()
        );
    }

    #[test]
    fn test_octal_values_implicit_correct_position() {
        // "perm: 0755" — the value '0755' starts at column 7 (1-indexed), offset 6.
        let yaml = "perm: 0755";
        let _value = Parser::parse_str(yaml).unwrap().unwrap();

        let rule = OctalValuesRule;
        let config = LintConfig::default();

        let lint_context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&lint_context, &config);
        assert!(!diagnostics.is_empty(), "expected a diagnostic for 0755");
        let span = diagnostics[0].span;
        assert_eq!(
            span.start.column().get(),
            7,
            "expected column 7 for octal value, got {}",
            span.start.column().get()
        );
        assert_eq!(
            span.start.offset(),
            6,
            "expected offset 6 for octal value, got {}",
            span.start.offset()
        );
    }

    #[test]
    fn test_octal_values_ignores_block_and_quoted_text() {
        let yaml =
            "script: |\n  chmod 0755 file\n  mode: 0644\nother: >\n  - 0o17\nq: \"a: 010\"\n";
        let lint_context = LintContext::new(yaml);
        let diagnostics = OctalValuesRule.diagnose(&lint_context, &LintConfig::default());
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_octal_values_flow_collections_and_keys() {
        let yaml = "a: [010, 0o17]\nb: {c: 010}\n? 010\n: x\n";
        let lint_context = LintContext::new(yaml);
        let diagnostics = OctalValuesRule.diagnose(&lint_context, &LintConfig::default());
        let at: Vec<_> = diagnostics
            .iter()
            .map(|d| (d.span.start.line().get(), d.span.start.column().get()))
            .collect();
        assert_eq!(at, [(1, 5), (1, 10), (2, 8), (3, 3)]);
    }

    #[test]
    fn test_octal_values_skips_tagged_and_bare_prefix() {
        let yaml = "a: !!str 010\nb: 0o\n";
        let lint_context = LintContext::new(yaml);
        let diagnostics = OctalValuesRule.diagnose(&lint_context, &LintConfig::default());
        assert_eq!(diagnostics, []);
    }
}
