//! Acceptance tests: a failure is printed once, with its path (#880).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

const CAUSE: &str = "invalid utf-8 sequence";

struct Streams {
    stdout: String,
    stderr: String,
}

/// Runs `fy` on a file that is not UTF-8.
fn run(args: &[&str]) -> Streams {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("d.yaml"), b"a: \xff\xfe\n").unwrap();
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .current_dir(dir.path())
        .args(args)
        .arg("d.yaml")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{args:?}");
    Streams {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[track_caller]
fn assert_stderr_once(args: &[&str], stderr: &str) {
    assert_eq!(stderr.matches(CAUSE).count(), 1, "{args:?}: {stderr}");
    assert_eq!(stderr.matches("d.yaml").count(), 1, "{args:?}: {stderr}");
}

#[test]
fn test_lint_non_utf8_prints_error_once() {
    let args = ["lint", "--no-config"];
    assert_stderr_once(&args, &run(&args).stderr);
}

#[test]
fn test_lint_fix_non_utf8_prints_error_once() {
    let args = ["lint", "--no-config", "--fix"];
    assert_stderr_once(&args, &run(&args).stderr);
}

/// The report holds the failure in one diagnostic, and stderr holds it once.
#[test]
fn test_lint_json_non_utf8_reports_message_once() {
    let args = ["lint", "--no-config", "--format", "json"];
    let streams = run(&args);
    assert_eq!(
        streams.stdout.matches(CAUSE).count(),
        1,
        "{}",
        streams.stdout
    );
    assert!(streams.stdout.contains("d.yaml"), "{}", streams.stdout);
    assert_stderr_once(&args, &streams.stderr);
}

#[test]
fn test_format_non_utf8_prints_error_once() {
    let args = ["format"];
    assert_stderr_once(&args, &run(&args).stderr);
}
