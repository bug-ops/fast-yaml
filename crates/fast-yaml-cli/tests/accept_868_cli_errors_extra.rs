//! Holdout acceptance tests: hints and rendering of wrapped errors (#868).

use fast_yaml_cli::color::ColorMode;
use fast_yaml_cli::error::{CliError, RaiseHint, format_error};
use fast_yaml_core::limits::{MaxAliasBytes, MaxDocuments, MaxScanAhead};
use fast_yaml_core::{DocumentIndex, LimitKind, ParseError, SourcePosition};

const fn limit(kind: LimitKind) -> ParseError {
    ParseError::LimitExceeded {
        kind,
        at: SourcePosition::START,
        document: DocumentIndex::FIRST,
    }
}

#[test]
fn test_raise_hint_for_other_limits_through_wrappers() {
    let cases = [
        (
            CliError::from(limit(LimitKind::AliasBytes(MaxAliasBytes::DEFAULT))),
            Some(RaiseHint::MaxAliasBytes),
        ),
        (
            CliError::from(limit(LimitKind::ScanAhead(MaxScanAhead::DEFAULT))),
            Some(RaiseHint::MaxScanAhead),
        ),
        (
            CliError::from(fast_yaml_parallel::Error::Parse {
                index: 0,
                source: limit(LimitKind::Documents(MaxDocuments::DEFAULT)),
            }),
            Some(RaiseHint::MaxDocuments),
        ),
        (
            CliError::from(limit(LimitKind::Documents(MaxDocuments::MAX))),
            None,
        ),
    ];
    for (error, hint) in cases {
        assert_eq!(RaiseHint::of(&error), hint, "{error}");
    }
}

#[cfg(feature = "linter")]
#[test]
fn test_raise_hint_for_lint_node_and_parse_limits() {
    use fast_yaml_linter::{LintConfig, LintError, Linter};
    let nodes = Linter::with_config(LintConfig::new().with_max_nodes(
        fast_yaml_linter::config::MaxLintNodes::new(std::num::NonZeroUsize::MIN),
    ))
    .lint("a: 1\nb: 2\n")
    .unwrap_err();
    assert_eq!(
        RaiseHint::of(&CliError::from(nodes)),
        Some(RaiseHint::MaxLintNodes)
    );
    let parse = LintError::ParseError(limit(LimitKind::ScanAhead(MaxScanAhead::DEFAULT)));
    assert_eq!(
        RaiseHint::of(&CliError::from(parse)),
        Some(RaiseHint::MaxScanAhead)
    );
}

#[test]
fn test_format_error_does_not_repeat_an_embedded_cause() {
    let error = CliError::from(fast_yaml_parallel::Error::Parse {
        index: 0,
        source: limit(LimitKind::Documents(MaxDocuments::DEFAULT)),
    });
    for color in [ColorMode::Plain, ColorMode::Ansi] {
        let text = format_error(&error, color);
        assert_eq!(text.matches("resource limit").count(), 1, "{text}");
        assert_eq!(text.matches("--max-documents").count(), 1, "{text}");
    }
}
