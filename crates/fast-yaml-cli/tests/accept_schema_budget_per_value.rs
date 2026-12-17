//! Acceptance test: a large invalid `OpenAPI` description lists its violation under a
//! discovered schema (#839).
//!
//! The schema is <https://spec.openapis.org/oas/3.0/schema/2024-10-18> (Apache-2.0).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;

const PATHS: usize = 560;
const INVALID: usize = 280;

fn spec() -> String {
    let mut out =
        String::from("openapi: 3.0.3\ninfo:\n  title: generated\n  version: '1'\npaths:\n");
    for path in 0..PATHS {
        writeln!(out, "  /r{path}:\n    get:").unwrap();
        if path == INVALID {
            out.push_str("      responses: 5\n");
            continue;
        }
        out.push_str(concat!(
            "      responses:\n",
            "        '200':\n",
            "          description: ok\n",
            "          content:\n",
            "            application/json:\n",
            "              schema:\n",
            "                type: object\n",
            "                properties:\n",
        ));
        for field in 0..6 {
            writeln!(
                out,
                concat!(
                    "                  f{}:\n",
                    "                    type: string\n",
                    "                    description: a response field\n",
                    "                    maxLength: 64"
                ),
                field
            )
            .unwrap();
        }
    }
    out
}

#[test]
fn a_large_invalid_openapi_file_lists_its_one_violation() {
    let dir = TempDir::new().unwrap();
    let schema =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/schema_budget/oas30.json");
    fs::copy(&schema, dir.path().join("oas30.json")).expect("vendored OpenAPI 3.0 schema");
    let spec = spec();
    let line = spec
        .lines()
        .position(|l| l == "      responses: 5")
        .unwrap()
        + 1;
    fs::write(dir.path().join("spec.yaml"), &spec).unwrap();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "rules:\n  schema:\n    path: oas30.json\n",
    )
    .unwrap();

    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .current_dir(dir.path())
        .args(["lint", "--format", "parsable", "spec.yaml"])
        .timeout(Duration::from_secs(300))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(!report.contains("refused"), "{report}");
    let schema_lines: Vec<&str> = report.lines().filter(|l| l.ends_with("(schema)")).collect();
    assert_eq!(schema_lines.len(), 1, "{report}");
    assert!(
        schema_lines[0].contains(&format!("spec.yaml:{line}:")),
        "{report}"
    );
    assert_eq!(output.status.code(), Some(2), "{report}");
}
