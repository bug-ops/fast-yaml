//! End-to-end tests of `fy lint --fix` and `--diff`.

use std::path::Path;

use assert_cmd::{Command, cargo_bin_cmd};
use predicates::prelude::*;
use tempfile::TempDir;

fn fy(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = cargo_bin_cmd!("fy");
    cmd.current_dir(dir)
        .args(["lint", "--no-config"])
        .args(args);
    cmd
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn the_output_cap_does_not_limit_what_is_fixed() {
    let dir = TempDir::new().unwrap();
    // Unfixable findings at the start of the file must not fill the cap either
    write(dir.path(), "a.yaml", "b: 1\nb:   \na: 1   \n");
    fy(dir.path(), &["--fix", "--max-diagnostics", "1", "a.yaml"])
        .assert()
        .code(2);
    assert_eq!(read(dir.path(), "a.yaml"), "b: 1\nb:\na: 1\n");

    let lines: String = (0..5000)
        .map(|i| format!("k{i}: v   \n"))
        .collect::<Vec<_>>()
        .concat();
    write(dir.path(), "many.yaml", &lines);
    fy(
        dir.path(),
        &["--fix", "--max-diagnostics", "100", "many.yaml"],
    )
    .assert()
    .success()
    .stderr(predicate::str::contains("safe fixes remain").not());
    assert_eq!(read(dir.path(), "many.yaml"), lines.replace("   \n", "\n"));
}

#[cfg(unix)]
#[test]
fn a_refused_symlink_does_not_keep_the_named_target_from_being_fixed() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "real.yaml", "a: 1  \n");
    write(dir.path(), "only.yaml", "a: 1  \n");
    std::os::unix::fs::symlink("real.yaml", dir.path().join("link.yaml")).unwrap();
    std::os::unix::fs::symlink("only.yaml", dir.path().join("alone.yaml")).unwrap();
    fy(
        dir.path(),
        &["--fix", "real.yaml", "link.yaml", "alone.yaml"],
    )
    .assert()
    .code(1)
    .stderr(predicate::str::contains("link.yaml"))
    .stderr(predicate::str::contains("alone.yaml"));
    assert_eq!(read(dir.path(), "real.yaml"), "a: 1\n");
    assert_eq!(read(dir.path(), "only.yaml"), "a: 1  \n");
}

#[test]
fn a_directory_is_previewed_and_then_fixed() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    write(dir.path(), "one.yaml", "a: 1  \n");
    write(dir.path(), "sub/two.yml", "b: [ 1 ]\n");
    write(dir.path(), "clean.yaml", "c: 1\n");
    fy(dir.path(), &["--diff", "."])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("-a: 1  \n+a: 1\n"))
        .stdout(predicate::str::contains("-b: [ 1 ]\n+b: [1]\n"))
        .stdout(predicate::str::contains("clean.yaml").not());
    assert_eq!(read(dir.path(), "one.yaml"), "a: 1  \n");

    fy(dir.path(), &["--fix", "."]).assert().success();
    assert_eq!(read(dir.path(), "one.yaml"), "a: 1\n");
    assert_eq!(read(dir.path(), "sub/two.yml"), "b: [1]\n");
    fy(dir.path(), &["--diff", "."])
        .assert()
        .success()
        .stdout("");
}

#[test]
fn stdin_is_previewed() {
    let dir = TempDir::new().unwrap();
    fy(dir.path(), &["--diff"])
        .write_stdin("a: 1  \n")
        .assert()
        .code(1)
        .stdout("--- <stdin>\n+++ <stdin>\n@@ -1,1 +1,1 @@\n-a: 1  \n+a: 1\n");
}

#[test]
fn files_listed_on_stdin_are_fixed_and_then_reported() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a.yaml", "a: 1  \nb: 1\nb: 2\n");
    fy(dir.path(), &["--fix", "--stdin-files"])
        .write_stdin("a.yaml\n")
        .assert()
        .code(2)
        .stdout(predicate::str::contains("duplicate-key"));
    assert_eq!(read(dir.path(), "a.yaml"), "a: 1\nb: 1\nb: 2\n");
}

#[test]
fn an_input_is_never_the_output() {
    let dir = TempDir::new().unwrap();
    let original = "a: 1  \n";
    write(dir.path(), "a.yaml", original);
    write(dir.path(), "b.yaml", original);
    for args in [
        &["--diff", "-o", "a.yaml", "a.yaml"][..],
        &["--diff", "-o", "b.yaml", "a.yaml", "b.yaml"],
        &["--diff", "-o", "a.yaml", "."],
        &["--fix", "-o", "a.yaml", "a.yaml"],
    ] {
        fy(dir.path(), args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("also an input"));
        assert_eq!(read(dir.path(), "a.yaml"), original, "{args:?}");
        assert_eq!(read(dir.path(), "b.yaml"), original, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_is_previewed_as_it_is_fixed() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "real.yaml", "a: 1  \n");
    std::os::unix::fs::symlink("real.yaml", dir.path().join("link.yaml")).unwrap();
    for mode in ["--diff", "--fix"] {
        for extra in [&["link.yaml"][..], &["--stdin-files"]] {
            fy(dir.path(), &[&[mode], extra].concat())
                .write_stdin("link.yaml\n")
                .assert()
                .code(1)
                .stdout(predicate::str::contains("+a: 1").not())
                .stderr(predicate::str::contains("link.yaml"));
        }
    }
    assert_eq!(read(dir.path(), "real.yaml"), "a: 1  \n");
}
