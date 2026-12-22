//! Holdout acceptance tests: other decode failures are printed once, with their path (#880).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

#[test]
fn test_decode_failures_print_the_cause_once() {
    let inputs: [(&[u8], &str); 2] = [
        (b"\x00\x00\xfe\xff\x00\x00\x00a", "UTF-32BE"),
        (b"ok: 1\nb: \xe2\x82", "incomplete utf-8 byte sequence"),
    ];
    let commands: [&[&str]; 3] = [
        &["lint", "--no-config"],
        &["convert", "json"],
        &["lint", "--no-config", "--fix", "--format", "github"],
    ];
    for (bytes, cause) in inputs {
        for args in commands {
            let dir = TempDir::new().unwrap();
            fs::create_dir(dir.path().join("sub")).unwrap();
            fs::write(dir.path().join("sub/in.yaml"), bytes).unwrap();
            let mut cmd: Command = cargo_bin_cmd!("fy");
            let output = cmd
                .current_dir(dir.path())
                .args(args)
                .arg("sub/in.yaml")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
            assert_eq!(stderr.matches(cause).count(), 1, "{args:?}: {stderr}");
            assert_eq!(stderr.matches("in.yaml").count(), 1, "{args:?}: {stderr}");
            if args.contains(&"--format") {
                assert_eq!(stdout.matches(cause).count(), 1, "{args:?}: {stdout}");
                assert!(stdout.contains("in.yaml"), "{args:?}: {stdout}");
            }
        }
    }
}
