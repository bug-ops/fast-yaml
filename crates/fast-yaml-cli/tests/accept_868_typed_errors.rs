//! Acceptance tests: the CLI routes typed errors (#868).

use fast_yaml_cli::color::ColorMode;
use fast_yaml_cli::error::{CliError, RaiseHint, format_error};
use fast_yaml_core::limits::{InputTooLarge, MaxDepth, MaxInputBytes};
use fast_yaml_core::{DocumentIndex, EmitError, LimitKind, ParseError, SourcePosition};

const fn depth_error() -> ParseError {
    ParseError::LimitExceeded {
        kind: LimitKind::Depth(MaxDepth::DEFAULT),
        at: SourcePosition::START,
        document: DocumentIndex::FIRST,
    }
}

fn too_large() -> InputTooLarge {
    InputTooLarge {
        size: 99,
        limit: MaxInputBytes::new(8).unwrap(),
    }
}

#[test]
fn test_raise_hint_follows_each_wrapped_limit_error() {
    let cases = [
        (CliError::from(depth_error()), RaiseHint::MaxDepth),
        (
            CliError::from(EmitError::Parse(depth_error())),
            RaiseHint::MaxDepth,
        ),
        (CliError::from(too_large()), RaiseHint::MaxInputBytes),
        (
            CliError::from(fast_yaml_parallel::Error::InputTooLarge(too_large())),
            RaiseHint::MaxInputBytes,
        ),
    ];
    for (error, hint) in cases {
        assert_eq!(RaiseHint::of(&error), Some(hint), "{error}");
    }
}

#[test]
fn test_format_error_prints_message_and_hint_once() {
    let text = format_error(&CliError::from(depth_error()), ColorMode::Plain);
    assert_eq!(text.matches("nesting depth").count(), 1, "{text}");
    assert_eq!(text.matches("--max-depth").count(), 1, "{text}");
}
