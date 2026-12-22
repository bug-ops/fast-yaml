//! Acceptance test: the linter error enums are exhaustive (#868).

use fast_yaml_linter::{ConfigFileError, LintError, Linter};

#[test]
fn test_linter_error_enums_are_exhaustive() {
    fn lint(error: &LintError) {
        match error {
            LintError::ParseError { .. }
            | LintError::TooManyNodes { .. }
            | LintError::InputTooLarge { .. } => {}
        }
    }
    fn config(error: &ConfigFileError) {
        match error {
            ConfigFileError::Io { .. }
            | ConfigFileError::Decode { .. }
            | ConfigFileError::Parse { .. }
            | ConfigFileError::Rejected { .. }
            | ConfigFileError::InvalidRules { .. }
            | ConfigFileError::NotAMapping { .. }
            | ConfigFileError::UnsupportedLocale { .. }
            | ConfigFileError::LimitNotPositive { .. }
            | ConfigFileError::LimitOutOfRange { .. }
            | ConfigFileError::UnknownKey { .. }
            | ConfigFileError::NotRegularFile { .. }
            | ConfigFileError::TooLarge { .. }
            | ConfigFileError::PatternBudget { .. }
            | ConfigFileError::Malformed { .. }
            | ConfigFileError::Extended { .. }
            | ConfigFileError::ExtendsCycle { .. }
            | ConfigFileError::ExtendsTooDeep { .. }
            | ConfigFileError::InvalidKey { .. } => {}
        }
    }
    lint(&Linter::default().lint("a: [").unwrap_err());
    config(&ConfigFileError::NotAMapping {
        path: "c.yaml".into(),
    });
}
