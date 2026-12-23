//! Acceptance tests: the read meter also covers the scans of a confined schema (#949).
#![cfg(feature = "schema")]

use std::fmt::Write as _;
use std::fs;
use std::sync::Arc;

use fast_yaml_linter::{LintConfig, Linter, SchemaFile};
use serde_json::{Value, json};
use tempfile::TempDir;

const REFUSED: &str = "schema validation refused";
const SCANNED: &str = "bytes scanned by pattern, format and other length-dependent checks";
const APPLICATIONS: &str = "schema applications";
const NOT_LISTED: &str = "does not match the schema, and listing why";

/// The schema diagnostics of `document` under a schema confined to its directory.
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

#[track_caller]
fn assert_accepted(schema: &Value, document: &str) {
    assert_eq!(findings(schema, document), Vec::<String>::new());
}

#[track_caller]
fn refusal(schema: &Value, document: &str) -> String {
    let mut found = findings(schema, document);
    assert_eq!(found.len(), 1, "{found:?}");
    let message = found.remove(0);
    assert!(message.contains(REFUSED), "{message}");
    message
}

/// The recursive tagged union of #888.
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

/// [`union`] with a pattern on the leaf string, which every level above it rescans.
fn union_with_leaf_pattern() -> Value {
    let mut schema = union();
    schema["$defs"]["text"]["properties"]["text"]["pattern"] = json!("^[a-z]*$");
    schema
}

/// [`union`] with a `note` string under a pattern on each row.
fn union_with_note() -> Value {
    let mut schema = union();
    schema["$defs"]["row"]["properties"]["note"] =
        json!({"type": "string", "pattern": "^[a-z ]*$"});
    schema
}

/// A block mapping of rows `depth` levels deep, each with `fan` children and `leaf` as text.
fn tree(depth: usize, fan: usize, leaf: &str) -> String {
    fn write(out: &mut String, indent: usize, depth: usize, fan: usize, leaf: &str) {
        let pad = " ".repeat(indent);
        if depth == 0 {
            writeln!(out, "{pad}kind: text\n{pad}text: {leaf}").unwrap();
            return;
        }
        writeln!(out, "{pad}kind: row").unwrap();
        for key in ["l", "r", "m"].into_iter().take(fan) {
            writeln!(out, "{pad}{key}:").unwrap();
            write(out, indent + 2, depth - 1, fan, leaf);
        }
    }
    let mut out = String::new();
    write(&mut out, 0, depth, fan, leaf);
    out
}

fn with_note(mut document: String, length: usize) -> String {
    writeln!(document, "note: {}", "x".repeat(length)).unwrap();
    document
}

#[test]
fn test_lint_accepts_tagged_union_depth_12_fan_out_2() {
    assert_accepted(&union(), &tree(12, 2, "x"));
}

#[test]
fn test_lint_accepts_tagged_union_chain_of_depth_23() {
    assert_accepted(&union(), &tree(23, 1, "x"));
}

/// Guard: passes before the change.
#[test]
fn test_lint_refuses_tagged_union_depth_13_fan_out_2() {
    let message = refusal(&union(), &tree(13, 2, "x"));
    assert!(message.contains(APPLICATIONS), "{message}");
}

/// Only the static scan charge is over its bound.
#[test]
fn test_lint_accepts_valid_file_over_the_static_scan_bound_only() {
    assert_accepted(
        &union_with_leaf_pattern(),
        &tree(12, 1, &"x".repeat(100_000)),
    );
}

#[test]
fn test_lint_refuses_to_list_invalid_file_over_the_static_scan_bound_only() {
    let message = refusal(
        &union_with_leaf_pattern(),
        &tree(12, 1, &"X".repeat(100_000)),
    );
    assert!(message.contains(NOT_LISTED), "{message}");
    assert!(message.contains(SCANNED), "{message}");
    assert!(!message.contains(APPLICATIONS), "{message}");
}

/// Guard: passes before the change. The meter runs out of units.
#[test]
fn test_lint_refuses_scans_past_what_the_meter_may_take_on() {
    let message = refusal(
        &union_with_leaf_pattern(),
        &tree(14, 1, &"x".repeat(1_000_000)),
    );
    assert!(message.contains(SCANNED), "{message}");
}

/// Guard: passes before the change. Only the applications are over, so the long string must not
/// lower the units of the meter.
#[test]
fn test_lint_accepts_chain_over_applications_with_one_long_scanned_string() {
    assert_accepted(&union_with_note(), &with_note(tree(22, 1, "x"), 300_000));
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_fan_out_over_applications_with_one_long_scanned_string() {
    assert_accepted(&union_with_note(), &with_note(tree(11, 2, "x"), 100_000));
}

/// Guard: passes before the change. Each string is scanned once, and together they are past
/// 512 MiB.
#[test]
fn test_lint_refuses_scans_of_each_value_once_past_the_bound() {
    let patterns: Vec<Value> = (0..150).map(|_| json!({"pattern": "^[a-z]*$"})).collect();
    let schema = json!({"items": {"allOf": patterns}});
    let document = format!("- {}\n", "a".repeat(1 << 20)).repeat(4);
    let found = findings(&schema, &document);
    let [message] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(message.contains("bytes scanned by pattern"), "{message}");
}
