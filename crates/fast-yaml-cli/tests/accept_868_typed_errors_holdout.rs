//! Holdout acceptance tests: the CLI routes typed errors (#868).
#![cfg(feature = "linter")]

use fast_yaml_cli::error::{CliError, RaiseHint};
use fast_yaml_core::limits::{InputTooLarge, MaxInputBytes};

#[test]
fn test_raise_hint_follows_lint_errors() {
    use fast_yaml_linter::LintError;
    let size = InputTooLarge {
        size: 99,
        limit: MaxInputBytes::new(8).unwrap(),
    };
    let error = CliError::from(LintError::InputTooLarge(size));
    assert_eq!(RaiseHint::of(&error), Some(RaiseHint::MaxInputBytes));
    let at_maximum = CliError::from(InputTooLarge {
        size: 99,
        limit: MaxInputBytes::MAX,
    });
    assert_eq!(RaiseHint::of(&at_maximum), None);
}
