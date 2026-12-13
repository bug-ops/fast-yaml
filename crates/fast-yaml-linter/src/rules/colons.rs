//! Rule to check spacing around colons.

use super::RuleId;
use super::spacing::SpaceViolation;
use crate::DiagnosticSink;
use crate::config::RuleName;
use crate::nodes::Node;
use serde::{Deserialize, Serialize};
use std::cell::LazyCell;

use crate::config::{Limit, RuleOptions};
use crate::{Finding, LintConfig, LintContext, Severity, SourceContext, tokenizer::TokenType};

/// Linting rule for colon spacing.
///
/// Validates spacing before and after colons in mappings.
///
/// Configuration options (see [`ColonsOptions`]):
/// - `max-spaces-before`: integer, -1 disables (default: 0)
/// - `max-spaces-after`: integer, -1 disables (default: 1)
///
/// Special cases (ignored):
/// - URLs (e.g., `http://`, `https://`)
/// - Time values (e.g., `12:30:45`)
///
/// # Examples
///
/// ```
/// use fast_yaml_linter::{rules::ColonsRule, rules::SourceRule, LintConfig};
/// use fast_yaml_core::Parser;
///
/// let rule = ColonsRule;
/// let yaml = "name: John";
///
/// let config = LintConfig::default();
///
/// let diagnostics = rule.diagnose(&fast_yaml_linter::LintContext::new(yaml), &config);
/// assert!(diagnostics.is_empty());
/// ```
pub struct ColonsRule;

/// Options of the colons rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case", default)]
pub struct ColonsOptions {
    /// Maximum spaces before a colon.
    pub max_spaces_before: Limit,
    /// Maximum spaces after a colon.
    pub max_spaces_after: Limit,
}

impl Default for ColonsOptions {
    fn default() -> Self {
        Self {
            max_spaces_before: Limit::Max(0),
            max_spaces_after: Limit::Max(1),
        }
    }
}

impl RuleOptions for ColonsOptions {}

impl super::LintRule for ColonsRule {
    fn id(&self) -> RuleId<'_> {
        RuleId::BuiltIn(RuleName::Colons)
    }

    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
}

impl super::SourceRule for ColonsRule {
    fn check_into(
        &self,
        context: &LintContext,
        config: &LintConfig,
        sink: &mut DiagnosticSink<'_>,
    ) {
        let source = context.source();
        let source_context = context.source_context();
        let tokenizer = context.flow_tokenizer();

        let options = &config.rules.colons.options;
        let max_spaces_before = options.max_spaces_before;
        let max_spaces_after = options.max_spaces_after;

        let colons = tokenizer.tokens(TokenType::Colon);
        // The node index is only needed once a single space before a colon is about to be reported
        let alias_ends = LazyCell::new(|| {
            context
                .nodes()
                .nodes()
                .filter_map(|node| match node {
                    Node::Alias { range, .. } => Some(range.end().get()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });

        for colon in colons {
            // Skip if colon is part of URL or time
            if is_url_or_time(source, colon.span.start.offset()) {
                continue;
            }

            // Check spaces before colon
            if let Some(diag) = check_spaces_before_colon(
                source,
                source_context,
                colon.span.start.offset(),
                max_spaces_before,
                &alias_ends,
            ) {
                sink.push(diag);
            }

            // Check spaces after colon
            if let Some(diag) = check_spaces_after_colon(
                source,
                source_context,
                colon.span.start.offset(),
                max_spaces_after,
            ) {
                sink.push(diag);
            }
        }
    }
}

/// Checks if a colon is part of a URL or time value.
fn is_url_or_time(source: &str, colon_offset: usize) -> bool {
    let bytes = source.as_bytes();

    let head = bytes.get(..colon_offset).unwrap_or_default();
    if [b"http".as_slice(), b"https", b"sftp", b"ftp"]
        .iter()
        .any(|scheme| head.ends_with(scheme))
    {
        return true;
    }

    // Check for time format: digit:digit (bytes are ASCII)
    if let (Some(before), Some(after)) = (
        colon_offset.checked_sub(1).and_then(|i| bytes.get(i)),
        bytes.get(colon_offset + 1),
    ) && before.is_ascii_digit()
        && after.is_ascii_digit()
    {
        return true;
    }

    false
}

/// Checks spaces before a colon.
fn check_spaces_before_colon(
    source: &str,
    source_context: &SourceContext<'_>,
    colon_offset: usize,
    max_spaces: Limit,
    alias_ends: &LazyCell<Vec<usize>, impl FnOnce() -> Vec<usize>>,
) -> Option<Finding> {
    if colon_offset == 0 {
        return None;
    }

    // Count spaces before colon using byte indexing for O(n) instead of O(n²)
    let bytes = source.as_bytes();
    let mut spaces = 0;
    let mut offset = colon_offset;

    while offset > 0 {
        offset -= 1;
        if bytes.get(offset) == Some(&b' ') {
            spaces += 1;
        } else {
            break;
        }
    }

    // A colon that opens its line (explicit-key `: value`) has indentation before it, not a gap
    let gap_start = colon_offset - spaces;
    let opens_line = gap_start == 0 || matches!(bytes.get(gap_start - 1), Some(b'\n' | b'\r'));
    if opens_line {
        return None;
    }

    // `*k:` scans as the alias `k:`, so one space is mandatory between an alias key and its colon
    let after_alias = spaces == 1 && alias_ends.binary_search(&(colon_offset - 1)).is_ok();

    if max_spaces.exceeded_by(spaces) && !after_alias {
        return Some(SpaceViolation::TooMany.finding(
            source_context,
            colon_offset,
            spaces,
            max_spaces,
            format!("too many spaces before colon (expected at most {max_spaces}, found {spaces})"),
        ));
    }

    None
}

/// Checks spaces after a colon.
fn check_spaces_after_colon(
    source: &str,
    source_context: &SourceContext<'_>,
    colon_offset: usize,
    max_spaces: Limit,
) -> Option<Finding> {
    let bytes = source.as_bytes();
    if colon_offset + 1 >= bytes.len() {
        return None;
    }

    // Count spaces after colon using byte indexing for O(n) instead of O(n²)
    let mut spaces = 0;
    let mut offset = colon_offset + 1;

    while offset < bytes.len() {
        if bytes.get(offset) == Some(&b' ') {
            spaces += 1;
            offset += 1;
        } else {
            break;
        }
    }

    // No token follows on this line (end of line, end of file or a comment), so yamllint
    // measures nothing.
    let next_is_eol_or_eof =
        offset >= bytes.len() || matches!(bytes.get(offset), Some(b'\n' | b'\r' | b'#'));
    if next_is_eol_or_eof {
        return None;
    }

    if max_spaces.exceeded_by(spaces) {
        return Some(SpaceViolation::TooMany.finding(
            source_context,
            offset,
            spaces,
            max_spaces,
            format!("too many spaces after colon (expected at most {max_spaces}, found {spaces})"),
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{RuleName, test_support::config_with_rule},
        rules::SourceRule,
    };

    #[test]
    fn test_colons_default_valid() {
        let yaml = "name: John";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_colons_too_many_spaces_before() {
        let yaml = "name : John";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("too many spaces before"));
    }

    #[test]
    fn test_colons_too_many_spaces_after() {
        let yaml = "name:  John";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert!(diagnostics[0].message.contains("too many spaces after"));
    }

    #[test]
    fn test_colons_columns_follow_yamllint() {
        let columns = |yaml: &str| -> Vec<usize> {
            ColonsRule
                .diagnose(&LintContext::new(yaml), &LintConfig::default())
                .iter()
                .map(|d| d.span.start.column().get())
                .collect()
        };
        assert_eq!(columns("key:   value\n"), [7]);
        assert_eq!(columns("g :  h\n"), [2, 5]);
        assert_eq!(columns("? k\n:   v\n"), [4]);
    }

    #[test]
    fn test_colons_allow_more_spaces_after() {
        let yaml = "name:  John";

        let rule = ColonsRule;
        let config = config_with_rule(RuleName::Colons, "{max-spaces-after: 2}");

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_colons_url_ignored() {
        let yaml = r#"url: "http://example.com""#;

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        // Should only flag the mapping colon, not the one in the URL
        assert!(diagnostics.is_empty() || diagnostics.len() <= 1);
    }

    #[test]
    fn test_colons_https_url_ignored() {
        let yaml = r#"url: "https://example.com""#;

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert!(diagnostics.is_empty() || diagnostics.len() <= 1);
    }

    #[test]
    fn test_colons_time_ignored() {
        let yaml = "time: 12:30:45";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        // Should only flag the mapping colon, not the ones in the time
        assert!(diagnostics.is_empty() || diagnostics.len() <= 1);
    }

    #[test]
    fn test_colons_flow_mapping() {
        let yaml = "{name: John, age: 30}";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_eq!(diagnostics, []);
    }

    #[test]
    fn test_colons_correct_location() {
        // Violation at line 3, not line 1
        let yaml = "line1: ok\nline2: ok\nline3 : bad";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert_ne!(diagnostics, []);
        assert_eq!(
            diagnostics[0].span.start.line().get(),
            3,
            "violation should be on line 3, got: {}",
            diagnostics[0].span.start.line().get()
        );
    }

    #[test]
    fn test_colons_multiple_violations() {
        let yaml = "name : John\nage :  30";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        // At least 2 violations (spaces before colons)
        assert!(diagnostics.len() >= 2);
    }

    /// Regression test for #190: trailing spaces after key colon must not be flagged.
    #[test]
    fn test_colons_trailing_whitespace_no_false_positive() {
        // "nested:  " has two trailing spaces but no inline value — must not fire.
        let yaml = "nested:  \n  a: 1\n";

        let rule = ColonsRule;
        let config = LintConfig::default();

        let context = LintContext::new(yaml);
        let diagnostics = rule.diagnose(&context, &config);
        assert!(
            diagnostics.is_empty(),
            "expected no diagnostics for trailing whitespace after key colon, got: {diagnostics:?}"
        );
    }

    fn before_messages(yaml: &str) -> Vec<String> {
        ColonsRule
            .diagnose(&LintContext::new(yaml), &LintConfig::default())
            .into_iter()
            .map(|d| d.message.into_owned())
            .filter(|m| m.contains("before colon"))
            .collect()
    }

    #[test]
    fn test_colons_alias_key_single_space_allowed() {
        assert_eq!(
            before_messages("base: &k a\nm:\n  *k : v\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            before_messages("base: &k a\nn: {*k : 1}\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn test_colons_alias_key_two_spaces_reported() {
        let found = before_messages("base: &k a\nm:\n  *k  : v\n");
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("found 2"));
    }

    #[test]
    fn test_colons_plain_key_after_alias_value_still_reported() {
        assert_eq!(before_messages("base: &k a\nm: *k\nname : v\n").len(), 1);
    }

    #[test]
    fn test_is_url_or_time() {
        let http_url = "url: http://example.com";
        assert!(is_url_or_time(http_url, 9)); // colon in "http:"

        let https = "url: https://example.com";
        assert!(is_url_or_time(https, 10)); // colon in "https:"

        let time = "time: 12:30";
        assert!(is_url_or_time(time, 8)); // colon in "12:30"

        let mapping = "name: John";
        assert!(!is_url_or_time(mapping, 4)); // mapping colon
    }
}
