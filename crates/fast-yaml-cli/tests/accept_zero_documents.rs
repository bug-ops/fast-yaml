//! Acceptance tests: a stream without document content holds no document (#844).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

const BLANK: [&str; 6] = [
    "  \n",
    "# c\n",
    "\n# c\n\n",
    "...\n",
    "# c\n...\n",
    "\u{FEFF}",
];

fn fy() -> Command {
    cargo_bin_cmd!("fy")
}

#[test]
fn convert_refuses_a_stream_without_documents_as_it_refuses_empty_input() {
    for input in BLANK {
        let output = fy()
            .args(["convert", "json"])
            .write_stdin(input)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{input:?}: {output:?}");
        assert!(
            stderr.contains("Empty YAML document"),
            "{input:?}: {stderr}"
        );
    }
}

#[test]
fn parse_prints_no_statistics_without_documents() {
    for input in BLANK {
        let output = fy()
            .args(["--no-color", "parse", "--stats"])
            .write_stdin(input)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{input:?}: {output:?}");
        assert!(!stdout.contains("Statistics"), "{input:?}: {stdout}");
    }
}

#[test]
fn the_schema_rule_does_not_validate_a_comment_only_file_as_null() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("s.json"), r#"{"type": "object"}"#).unwrap();
    fs::write(dir.path().join("d.yaml"), "# nothing yet\n").unwrap();
    fy().current_dir(dir.path())
        .args(["lint", "--no-config", "--schema", "s.json", "d.yaml"])
        .assert()
        .success();
}
