//! Acceptance test: one pass of `fix_source` applies every safe fix (#851).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use fast_yaml_linter::config::CustomRuleCode;
use fast_yaml_linter::rules::{LintRule, Rule, RuleId, SourceRule};
use fast_yaml_linter::{
    DiagnosticSink, FixOutcome, LintConfig, LintContext, Linter, Severity, fix_source,
};

/// Reports nothing and counts how often the linter ran.
struct CountRuns {
    code: CustomRuleCode,
    runs: Arc<AtomicUsize>,
}

impl LintRule for CountRuns {
    fn id(&self) -> RuleId<'_> {
        RuleId::Custom(&self.code)
    }

    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
}

impl SourceRule for CountRuns {
    fn check_into(&self, _: &LintContext, _: &LintConfig, _: &mut DiagnosticSink<'_>) {
        self.runs.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn more_than_100_000_fixes_are_applied_in_one_pass() {
    const LINES: usize = 100_001;
    let runs = Arc::new(AtomicUsize::new(0));
    let mut linter = Linter::default();
    linter
        .add_rule(Rule::Source(Box::new(CountRuns {
            code: CustomRuleCode::new("count-runs").unwrap(),
            runs: Arc::clone(&runs),
        })))
        .unwrap();

    let source = "- a   \n".repeat(LINES);
    let FixOutcome::Fixed(fixed) = fix_source(&linter, &source, None).unwrap() else {
        panic!("nothing fixed");
    };

    assert_eq!(fixed.applied, LINES);
    assert_eq!(fixed.text, "- a\n".repeat(LINES));
    assert!(!fixed.incomplete);
    // The source and the one fixed candidate
    assert_eq!(runs.load(Ordering::Relaxed), 2);
}
