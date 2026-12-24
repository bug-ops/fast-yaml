//! `fy lint` reports the same unresolved `$ref` of a broken schema on every run (#959).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

/// Each run is a process with its own order of retrieval.
const RUNS: usize = 20;

#[test]
fn test_lint_names_the_same_reference_on_every_run() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("s.json"),
        r#"{"allOf":[{"$ref":"b.json"},{"$ref":"urn:nothing:here"},{"$ref":"nofile.json"}]}"#,
    )
    .unwrap();
    fs::write(dir.path().join("b.json"), r#"{"type":"object"}"#).unwrap();
    fs::write(dir.path().join("d.yaml"), "a: 1\n").unwrap();

    for _ in 0..RUNS {
        let mut cmd: Command = cargo_bin_cmd!("fy");
        let output = cmd
            .current_dir(dir.path())
            .args(["lint", "--schema", "s.json", "d.yaml"])
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{stderr}");
        assert!(
            stderr.contains("invalid schema") && stderr.contains("nofile.json' is not present"),
            "{stderr}"
        );
    }
}
