//! Holdout tests: the read meter also covers scans (#949).
#![cfg(feature = "schema")]

use std::fmt::Write as _;
use std::fs;
use std::sync::Arc;

use fast_yaml_linter::{LintConfig, Linter, SchemaFile};
use serde_json::{Value, json};
use tempfile::TempDir;

fn findings(schema: &Value, document: &str) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("s.json");
    fs::write(&path, schema.to_string()).unwrap();
    let schema = SchemaFile::new(path)
        .confined_to(dir.path())
        .load()
        .unwrap();
    Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)))
        .lint(document)
        .unwrap()
        .into_iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "schema")
        .map(|diagnostic| diagnostic.message.chars().take(400).collect())
        .collect()
}

/// The tagged union of #888 with its base under `allOf` and a pattern on the leaf string.
fn union() -> Value {
    let node = json!({"$ref": "#/$defs/n"});
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/$defs/n",
        "$defs": {
            "base": {"type": "object", "required": ["kind"], "properties": {"kind": {"type": "string"}}},
            "row": {
                "properties": {
                    "kind": {"const": "row"}, "l": node, "m": node, "r": node,
                    "note": {"type": "string", "pattern": "^[a-z ]*$"}
                },
                "required": ["l"]
            },
            "text": {
                "properties": {"kind": {"const": "text"}, "text": {"type": "string", "pattern": "^[a-z]*$"}},
                "required": ["text"]
            },
            "n": {
                "allOf": [{"$ref": "#/$defs/base"}],
                "oneOf": [{"$ref": "#/$defs/row"}, {"$ref": "#/$defs/text"}],
                "unevaluatedProperties": false
            }
        }
    })
}

fn chain(depth: usize, leaf: &str) -> String {
    let mut out = String::new();
    for level in 0..depth {
        let pad = "  ".repeat(level);
        writeln!(out, "{pad}kind: row\n{pad}l:").unwrap();
    }
    let pad = "  ".repeat(depth);
    writeln!(out, "{pad}kind: text\n{pad}text: {leaf}").unwrap();
    out
}

#[test]
fn test_lint_accepts_chain_of_depth_26_with_base_under_all_of() {
    assert_eq!(findings(&union(), &chain(26, "x")), Vec::<String>::new());
}

#[test]
fn test_lint_refuses_to_list_deeper_invalid_file_by_the_scan_bound() {
    let found = findings(&union(), &chain(14, &"X".repeat(100_000)));
    let [message] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(message.contains("listing why"), "{message}");
    assert!(message.contains("bytes scanned by pattern"), "{message}");
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_long_note_of_3_mib_over_applications() {
    let mut document = chain(21, "x");
    writeln!(document, "note: {}", "x".repeat(3_000_000)).unwrap();
    assert_eq!(findings(&union(), &document), Vec::<String>::new());
}
