//! Holdout acceptance tests: a failure is printed once, with its path (#880).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

#[test]
fn test_other_modes_non_utf8_print_error_once() {
    for args in [
        &["lint", "--no-config", "--diff"][..],
        &["lint", "--no-config", "--format", "sarif"],
        &["parse"],
    ] {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("d.yaml"), b"a: \xff\xfe\n").unwrap();
        let mut cmd: Command = cargo_bin_cmd!("fy");
        let output = cmd
            .current_dir(dir.path())
            .args(args)
            .arg("d.yaml")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let cause = "invalid utf-8 sequence";
        assert_eq!(stderr.matches(cause).count(), 1, "{args:?}: {stderr}");
        assert_eq!(stderr.matches("d.yaml").count(), 1, "{args:?}: {stderr}");
        if args.contains(&"--format") {
            assert_eq!(stdout.matches(cause).count(), 1, "{args:?}: {stdout}");
            assert!(stdout.contains("d.yaml"), "{args:?}: {stdout}");
        }
    }
}
