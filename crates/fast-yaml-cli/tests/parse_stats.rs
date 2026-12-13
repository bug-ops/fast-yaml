//! `fy parse --stats` prints through the reporter (#628).

use assert_cmd::cargo_bin_cmd;
use predicates::prelude::*;

const SOURCE: &str = "a:\n  b: 1\n  c: [1, 2]\n";

#[test]
fn stats_are_printed_to_stdout() {
    cargo_bin_cmd!("fy")
        .args(["--no-color", "parse", "--stats"])
        .write_stdin(SOURCE)
        .assert()
        .success()
        .stdout("✓ YAML is valid\n\nStatistics:\n  Keys: 3\n  Max depth: 3\n");
}

#[test]
fn quiet_still_prints_the_stats_that_were_asked_for() {
    cargo_bin_cmd!("fy")
        .args(["--no-color", "-q", "parse", "--stats"])
        .write_stdin(SOURCE)
        .assert()
        .success()
        .stdout(predicate::str::contains("Keys: 3"));
}

#[test]
fn stats_are_not_printed_without_the_flag() {
    cargo_bin_cmd!("fy")
        .args(["--no-color", "parse"])
        .write_stdin(SOURCE)
        .assert()
        .success()
        .stdout("✓ YAML is valid\n");
}

#[test]
fn stats_cover_every_document_of_a_stream() {
    cargo_bin_cmd!("fy")
        .args(["--no-color", "parse", "--stats"])
        .write_stdin("a: 1\nb: [x, y]\n---\nc: null\nd: 5\ne: 6\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("Keys: 5\n  Max depth: 2"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_write_of_the_report_fails_the_command() {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let status = std::process::Command::new(assert_cmd::cargo::cargo_bin!("fy"))
        .args(["parse", "--stats", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(full)
        .status()
        .unwrap();
    assert!(!status.success());
}
