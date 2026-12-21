//! Acceptance tests for the per-file work budget of a discovered-config schema (#832).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::process::Output;
use std::time::Duration;
use tempfile::TempDir;

/// The issue's reproduction: 9000 patterns over `keys` keys (the issue uses 50000).
fn repro(keys: usize) -> TempDir {
    let dir = TempDir::new().unwrap();
    let patterns: Vec<String> = (0..9000)
        .map(|i| format!(r#""a.*b{i}$": {{"type": "integer"}}"#))
        .collect();
    fs::write(
        dir.path().join("s.json"),
        format!(r#"{{"patternProperties": {{{}}}}}"#, patterns.join(",")),
    )
    .unwrap();
    let mut data = String::new();
    for i in 0..keys {
        writeln!(data, "k{i}: 1").unwrap();
    }
    fs::write(dir.path().join("d.yaml"), data).unwrap();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "rules:\n  schema:\n    path: s.json\n",
    )
    .unwrap();
    dir
}

fn lint(dir: &TempDir, args: &[&str]) -> Output {
    let mut cmd: Command = cargo_bin_cmd!("fy");
    cmd.current_dir(dir.path())
        .arg("lint")
        .args(args)
        .arg("d.yaml")
        .timeout(Duration::from_secs(300))
        .output()
        .unwrap()
}

#[test]
fn a_discovered_schema_over_the_file_budget_is_refused() {
    let dir = repro(50_000);
    let output = lint(&dir, &["--format", "parsable"]);
    let report = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(2), "{report}");
    assert!(
        report.contains("d.yaml:1:1")
            && report.contains("schema validation refused: the file needs more than")
            && report
                .contains("schema applications (discovered config); pass --config or --schema"),
        "{report}"
    );
    let schema_lines = report.lines().filter(|l| l.ends_with("(schema)")).count();
    assert_eq!(schema_lines, 1, "{report}");
}

/// Passes before the change: an explicit schema or config is never refused.
#[test]
#[ignore = "full validation takes minutes in a debug build; run with --release --run-ignored all"]
fn an_explicit_schema_is_never_refused() {
    let dir = repro(5_000);
    for args in [["--schema", "s.json"], ["--config", ".fast-yaml.yaml"]] {
        let output = lint(&dir, &args);
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!all.contains("refused"), "{args:?}: {all}");
    }
}
