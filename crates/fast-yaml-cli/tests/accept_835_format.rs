//! Acceptance tests: a comment above an empty explicit key stays above the entry (#835).

use assert_cmd::{Command, cargo_bin_cmd};

fn format(input: &str) -> String {
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd.arg("format").write_stdin(input).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[track_caller]
fn assert_prefix(input: &str, prefix: &str) {
    let out = format(input);
    assert!(out.starts_with(prefix), "{input:?} gave {out:?}");
    assert_eq!(out.matches("# c").count(), 1, "{out:?}");
    assert!(out.contains("v2"), "{out:?}");
    assert_eq!(format(&out), out, "not idempotent");
}

#[test]
fn comment_and_blank_line_stay_above_the_empty_key() {
    assert_prefix("k: v\n\n# c\n?\n: v2\n", "k: v\n\n# c\nnull:");
}

#[test]
fn comment_without_blank_line_stays_above_the_empty_key() {
    assert_prefix("k: v\n# c\n?\n: v2\n", "k: v\n# c\nnull:");
}

#[test]
fn comment_stays_above_a_nested_empty_key() {
    assert_prefix(
        "a:\n  k: v\n\n  # c\n  ?\n  : v2\n",
        "a:\n  k: v\n\n  # c\n  null:",
    );
}
