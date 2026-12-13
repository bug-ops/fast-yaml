//! Registration of the `lint-directive` rule.

use super::RuleId;
use crate::DiagnosticSink;
use crate::config::RuleName;
use crate::{LintConfig, LintContext, Severity};

/// Settings holder for problems in inline lint directives.
///
/// Its diagnostics are produced by the directive scanner (see `crate::directives`), which
/// needs the whole comment set; the rule itself reports nothing and exists so that
/// `lint-directive` is enabled and given a severity like every other rule.
pub struct LintDirectiveRule;

impl super::LintRule for LintDirectiveRule {
    fn id(&self) -> RuleId<'_> {
        RuleId::BuiltIn(RuleName::LintDirective)
    }

    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
}

impl super::SourceRule for LintDirectiveRule {
    fn check_into(
        &self,
        _context: &LintContext,
        _config: &LintConfig,
        _sink: &mut DiagnosticSink<'_>,
    ) {
    }
}
