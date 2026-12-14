//! Comments above an entry with an empty explicit key stay above it (#835).

use fast_yaml_core::{Emitter, EmitterConfig};

#[track_caller]
fn assert_formats(input: &str, expected: &str) {
    let config = EmitterConfig::new();
    let out = Emitter::format_with_config(input, &config).unwrap();
    assert_eq!(out, expected, "{input:?}");
    assert_eq!(
        Emitter::format_with_config(&out, &config).unwrap(),
        out,
        "not idempotent: {input:?}"
    );
}

#[test]
fn comment_and_blank_line_precede_the_key() {
    assert_formats("k: v\n\n# c\n?\n: v2\n", "k: v\n\n# c\nnull: v2\n");
}

#[test]
fn trailing_comment_of_the_previous_entry_stays() {
    assert_formats("k: v # t\n# c\n?\n: v2\n", "k: v # t\n# c\nnull: v2\n");
}

#[test]
fn comment_precedes_a_nested_empty_key() {
    assert_formats(
        "a:\n  k: v\n\n  # c\n  ?\n  : v2\n",
        "a:\n  k: v\n\n  # c\n  null: v2\n",
    );
}

#[test]
fn comment_precedes_an_empty_key_without_a_value() {
    assert_formats("k: v\n# c\n?\nz: 1\n", "k: v\n# c\nnull: null\nz: 1\n");
}

#[test]
fn comment_precedes_an_empty_key_without_an_indicator() {
    assert_formats("k: v\n# c\n: v2\n", "k: v\n# c\nnull: v2\n");
}

#[test]
fn comment_precedes_an_empty_key_after_a_null_value() {
    assert_formats("k:\n# c\n?\n: v2\n", "k: null\n# c\nnull: v2\n");
    assert_formats("k:\n# c\n: v2\n", "k: null\n# c\nnull: v2\n");
}

#[test]
fn comment_precedes_a_tagged_or_anchored_empty_key() {
    assert_formats("k: v\n# c\n? !!str\n: v2\n", "k: v\n# c\n!!str : v2\n");
    assert_formats("k: v\n# c\n? &a\n: v2\n", "k: v\n# c\n&a null: v2\n");
}
