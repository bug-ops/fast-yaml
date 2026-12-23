//! Holdout tests: one read meter serves a whole file of a discovered-config schema (#895).

use assert_cmd::{Command, cargo_bin_cmd};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

fn lint(schema: &Value, doc: &str) -> (Option<i32>, String) {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("s.json"), schema.to_string()).unwrap();
    fs::write(dir.path().join("d.yaml"), doc).unwrap();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "rules:\n  schema:\n    path: s.json\n  line-length: disable\n",
    )
    .unwrap();
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .current_dir(dir.path())
        .args(["lint", "--format", "parsable", "d.yaml"])
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    (output.status.code(), report.chars().take(2000).collect())
}

fn union() -> Value {
    let node = json!({"$ref": "#/$defs/n"});
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/$defs/n",
        "$defs": {
            "base": {"type": "object", "required": ["kind"], "properties": {"kind": {"type": "string"}}},
            "row": {"properties": {"kind": {"const": "row"}, "l": node, "m": node, "r": node}, "required": ["l"]},
            "text": {"properties": {"kind": {"const": "text"}, "text": {"type": "string"}}, "required": ["text"]},
            "n": {
                "$ref": "#/$defs/base",
                "oneOf": [{"$ref": "#/$defs/row"}, {"$ref": "#/$defs/text"}],
                "unevaluatedProperties": false
            }
        }
    })
}

fn tree(depth: usize) -> String {
    fn write(out: &mut String, indent: usize, depth: usize) {
        let pad = " ".repeat(indent);
        if depth == 0 {
            writeln!(out, "{pad}kind: text\n{pad}text: x").unwrap();
            return;
        }
        writeln!(out, "{pad}kind: row").unwrap();
        for key in ["l", "r"] {
            writeln!(out, "{pad}{key}:").unwrap();
            write(out, indent + 2, depth - 1);
        }
    }
    let mut out = String::new();
    write(&mut out, 0, depth);
    out
}

/// Each document takes about 15M of the 50M, so two fit the one meter.
#[test]
fn two_documents_over_the_static_limit_share_the_meter_and_are_accepted() {
    let doc = format!("{}---\n{}", tree(11), tree(11));
    let (code, report) = lint(&union(), &doc);
    assert!(!report.contains("refused"), "{report}");
    assert_eq!(code, Some(0), "{report}");
}

#[test]
fn an_invalid_second_document_is_reported_as_a_mismatch() {
    let doc = format!("{}---\nkind: text\n", tree(11));
    let (code, report) = lint(&union(), &doc);
    assert!(
        report.contains("the file does not match the schema, and listing why needs more than"),
        "{report}"
    );
    assert_eq!(code, Some(2), "{report}");
}

/// Guard: passes before the change. Four documents need more than one meter holds.
#[test]
fn documents_that_together_exhaust_the_meter_are_refused() {
    let doc = vec![tree(11); 4].join("---\n");
    let (code, report) = lint(&union(), &doc);
    assert!(
        report.contains("schema validation refused") && report.contains("schema applications"),
        "{report}"
    );
    assert_eq!(code, Some(2), "{report}");
}
