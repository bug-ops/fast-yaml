//! A `fy lint` batch restarts itself once without the macOS large-block cache (#836).

#![cfg(all(target_os = "macos", feature = "linter"))]

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

const RESTART: &str = "restarting with MallocLargeCache=0";

fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    for name in ["a.yaml", "b.yaml"] {
        fs::write(dir.path().join(name), "key: 1\nkey: 2\n").unwrap();
    }
    dir
}

fn lint(dir: &TempDir, args: &[&str]) -> Command {
    let mut cmd = cargo_bin_cmd!("fy");
    cmd.current_dir(dir.path())
        .env_remove("MallocLargeCache")
        .env("RUST_LOG", "fy=debug")
        .arg("lint")
        .args(args);
    cmd
}

/// Exit code, stdout and the number of restarts of a run.
fn run(cmd: &mut Command) -> (Option<i32>, String, usize) {
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        stderr.matches(RESTART).count(),
    )
}

#[test]
fn a_batch_restarts_once_and_reports_every_file() {
    let dir = project();
    let (code, stdout, restarts) = run(&mut lint(&dir, &["a.yaml", "b.yaml"]));
    assert_eq!(restarts, 1);
    assert_eq!(code, Some(2), "{stdout}");
    assert!(stdout.contains("a.yaml:"), "{stdout}");
    assert!(stdout.contains("b.yaml:"), "{stdout}");
}

#[test]
fn a_stdin_file_list_is_read_after_the_restart() {
    let dir = project();
    let mut cmd = lint(&dir, &["--stdin-files"]);
    cmd.write_stdin("a.yaml\nb.yaml\n");
    let (code, stdout, restarts) = run(&mut cmd);
    assert_eq!(restarts, 1);
    assert_eq!(code, Some(2), "{stdout}");
    assert!(stdout.contains("a.yaml:"), "{stdout}");
    assert!(stdout.contains("b.yaml:"), "{stdout}");
}

#[test]
fn an_invalid_rust_log_is_reported_once() {
    let dir = project();
    let mut cmd = lint(&dir, &["a.yaml", "b.yaml"]);
    let out = cmd.env("RUST_LOG", "bogus[").output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(
        stderr.matches("ignoring invalid RUST_LOG").count(),
        1,
        "{stderr}"
    );
}

#[test]
fn a_variable_set_by_the_user_is_kept() {
    let dir = project();
    let mut cmd = lint(&dir, &["a.yaml", "b.yaml"]);
    cmd.env("MallocLargeCache", "1");
    let (code, _, restarts) = run(&mut cmd);
    assert_eq!(restarts, 0);
    assert_eq!(code, Some(2));
}

#[test]
fn a_single_file_does_not_restart() {
    let dir = project();
    let (code, _, restarts) = run(&mut lint(&dir, &["a.yaml"]));
    assert_eq!(restarts, 0);
    assert_eq!(code, Some(2));
}
