//! Acceptance tests for the ecosystem lint presets (#770).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use tempfile::TempDir;

const PRESETS: [&str; 4] = ["kubernetes", "github-actions", "compose", "gitlab-ci"];

fn lint_with(dir: &TempDir, preset: &str, input: &str) -> (Option<i32>, String) {
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        format!("extends: {preset}\n"),
    )
    .unwrap();
    fs::write(dir.path().join("x.yaml"), input).unwrap();
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .current_dir(dir.path())
        .args(["lint", "--format", "parsable", "x.yaml"])
        .output()
        .unwrap();
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.code(), report)
}

#[test]
fn every_preset_name_loads_without_a_file_of_that_name() {
    for preset in PRESETS {
        let dir = TempDir::new().unwrap();
        let (code, report) = lint_with(&dir, preset, "---\nk: v\n");
        assert_eq!(code, Some(0), "{preset}: {report}");
    }
}

#[test]
fn every_preset_keeps_the_duplicate_key_rule() {
    for preset in PRESETS {
        let dir = TempDir::new().unwrap();
        let (code, report) = lint_with(&dir, preset, "---\nk: 1\nk: 2\n");
        assert_eq!(code, Some(2), "{preset}: {report}");
        assert!(report.contains("duplicate"), "{preset}: {report}");
    }
}

#[test]
fn github_actions_accepts_the_on_key() {
    let dir = TempDir::new().unwrap();
    let (code, report) = lint_with(&dir, "github-actions", "---\non:\n  push: {}\n");
    assert_eq!(code, Some(0), "{report}");
    assert!(!report.contains("truthy"), "{report}");
}

#[test]
fn a_preset_name_beats_a_file_of_the_same_name() {
    for preset in PRESETS {
        let dir = TempDir::new().unwrap();
        fs::write(
            dir.path().join(preset),
            "rules:\n  key-duplicates: disable\n",
        )
        .unwrap();
        let (code, report) = lint_with(&dir, preset, "---\nk: 1\nk: 2\n");
        assert_eq!(code, Some(2), "{preset}: {report}");
    }
}
