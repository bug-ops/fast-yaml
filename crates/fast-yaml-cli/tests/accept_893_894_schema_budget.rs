//! Acceptance tests: what a discovered schema is charged for when listing errors repeats work
//! (#893) and when member names are looked up (#894).

use assert_cmd::{Command, cargo_bin_cmd};
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";
const SCANNED: &str = "bytes scanned by pattern, format and other length-dependent checks";
const LISTING: &str = "does not match the schema, and listing why needs more than";

/// Lints `doc` with `schema` found through a discovered config: the exit code, none for a killed
/// run, and the head of the report.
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
        .timeout(Duration::from_secs(120))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout)
        .chars()
        .take(2000)
        .collect();
    (output.status.code(), report)
}

#[track_caller]
fn assert_validated(schema: &Value, doc: &str, code: i32) {
    let (actual, report) = lint(schema, doc);
    assert!(!report.contains("refused"), "{report}");
    assert_eq!(actual, Some(code), "{report}");
}

#[track_caller]
fn assert_refused(schema: &Value, doc: &str, because: &[&str]) {
    let (code, report) = lint(schema, doc);
    assert!(
        report.contains("schema validation refused")
            && because.iter().all(|part| report.contains(part)),
        "expected a refusal ({because:?}), got code {code:?}: {report}"
    );
    assert_eq!(code, Some(2), "{report}");
}

/// 200 patterns, and a type when `typed`.
fn patterns(typed: bool) -> Value {
    let mut all = vec![json!({"pattern": "^(a|b)*$"}); 200];
    if typed {
        all.push(json!({"type": "integer"}));
    }
    json!({"allOf": all})
}

/// `leaf` under `levels` nested `anyOf`, as the value of `v`.
fn under_any_of(mut leaf: Value, levels: usize) -> Value {
    for _ in 0..levels {
        leaf = json!({"anyOf": [leaf]});
    }
    json!({"$schema": DRAFT, "properties": {"v": leaf}})
}

fn value_of_len(len: usize) -> String {
    format!("v: {}\n", "a".repeat(len))
}

#[test]
fn test_lint_refuses_listing_under_nested_any_of() {
    assert_refused(
        &under_any_of(patterns(true), 40),
        &value_of_len(50_000),
        &[LISTING, SCANNED],
    );
}

/// Guard: passes before the change.
#[test]
fn test_lint_reports_an_invalid_value_under_one_any_of() {
    assert_validated(&under_any_of(patterns(true), 1), &value_of_len(50_000), 2);
}

/// Guard: passes before the change. A document that matches is not listed twice.
#[test]
fn test_lint_accepts_a_valid_value_under_nested_any_of() {
    assert_validated(
        &under_any_of(patterns(false), 40),
        &value_of_len(100_000),
        0,
    );
}

/// One `anyOf` per level of the document.
#[test]
fn test_lint_refuses_listing_under_any_of_spread_over_the_document() {
    let schema = json!({
        "$schema": DRAFT,
        "$ref": "#/$defs/n",
        "$defs": {
            "leaf": patterns(true),
            "n": {"anyOf": [{"properties": {
                "a": {"$ref": "#/$defs/n"},
                "v": {"$ref": "#/$defs/leaf"}
            }}]}
        }
    });
    let depth = 60;
    let mut doc = String::new();
    for level in 0..depth {
        writeln!(doc, "{}a:", " ".repeat(level)).unwrap();
    }
    writeln!(doc, "{}v: {}", " ".repeat(depth), "a".repeat(40_000)).unwrap();
    assert_refused(&schema, &doc, &[LISTING, SCANNED]);
}

/// `count` distinct members.
fn members(count: usize) -> String {
    let mut doc = String::new();
    for i in 0..count {
        writeln!(doc, "m{i:07}: 1").unwrap();
    }
    doc
}

fn many_properties(count: usize) -> Value {
    let properties: Map<String, Value> = (0..count).map(|i| (format!("p{i}"), json!({}))).collect();
    json!({"$schema": DRAFT, "properties": properties})
}

#[test]
fn test_lint_refuses_many_members_looked_up_among_many_properties() {
    assert_refused(&many_properties(60_000), &members(100_000), &[SCANNED]);
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_members_looked_up_among_many_properties_within_budget() {
    assert_validated(&many_properties(20_000), &members(100_000), 0);
}

/// Each member is looked up in every part of every `unevaluatedProperties`.
#[test]
fn test_lint_refuses_lookups_in_every_part_of_unevaluated_properties() {
    let parts: Map<String, Value> = (0..64)
        .map(|i| {
            let mut part = json!({"properties": {}});
            part["properties"][format!("p{i}")] = json!(true);
            (format!("k{i}"), part)
        })
        .collect();
    let all: Vec<Value> = (0..140)
        .map(|i| {
            json!({
                "title": i.to_string(),
                "dependentSchemas": parts,
                "unevaluatedProperties": {"type": "integer"}
            })
        })
        .collect();
    let mut doc = members(100_000);
    for i in 0..64 {
        writeln!(doc, "k{i}: 1").unwrap();
    }
    assert_refused(&json!({"$schema": DRAFT, "allOf": all}), &doc, &[SCANNED]);
}

/// Names of 900 bytes that differ only in the middle are compared whole.
#[test]
fn test_lint_refuses_comparisons_of_long_names() {
    let name = |i: usize| format!("{}{i:04}{}", "n".repeat(446), "n".repeat(450));
    let properties: Map<String, Value> = (0..14).map(|i| (name(i), json!(true))).collect();
    let all: Vec<Value> = (0..300)
        .map(|i| {
            json!({
                "title": i.to_string(),
                "properties": properties,
                "additionalProperties": {"type": "integer"}
            })
        })
        .collect();
    let mut doc = String::new();
    for i in 100..6000 {
        writeln!(doc, "{}: 1", name(i)).unwrap();
    }
    assert_refused(&json!({"$schema": DRAFT, "allOf": all}), &doc, &[SCANNED]);
}

/// `branches` object schemas with 14 names of their own each, all of which apply.
fn composed(branches: usize) -> Value {
    let all: Vec<Value> = (0..branches)
        .map(|branch| {
            let properties: Map<String, Value> = (0..14)
                .map(|name| (format!("p{branch}x{name}"), json!(true)))
                .collect();
            json!({"properties": properties})
        })
        .collect();
    json!({"$schema": DRAFT, "allOf": all})
}

#[test]
fn test_lint_refuses_a_large_composed_schema() {
    assert_refused(&composed(4000), "a: 1\n", &["too many member names"]);
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_composed_schemas() {
    assert_validated(&composed(200), "a: 1\n", 0);

    // Models that extend a shared base, as an `OpenAPI` document composes them
    let names = |prefix: &str, count: usize| -> Map<String, Value> {
        (0..count)
            .map(|i| (format!("{prefix}{i}"), json!({"type": "integer"})))
            .collect()
    };
    let mut defs = Map::new();
    let mut models = Map::new();
    let mut doc = String::new();
    defs.insert(
        "base".to_owned(),
        json!({"type": "object", "properties": names("b", 40), "required": ["b0"]}),
    );
    for i in 0..400 {
        let model = json!({"allOf": [
            {"$ref": "#/$defs/base"},
            {"type": "object", "properties": names("m", 12), "required": ["m0"]}
        ]});
        defs.insert(format!("m{i}"), model);
        models.insert(format!("k{i}"), json!({"$ref": format!("#/$defs/m{i}")}));
        writeln!(doc, "k{i}: {{b0: 1, m0: 2}}").unwrap();
    }
    let schema = json!({"$schema": DRAFT, "$defs": defs, "properties": models});
    assert_validated(&schema, &doc, 0);
}
