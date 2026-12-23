//! Acceptance tests: the dynamic read meter of a discovered-config schema (#895).

use assert_cmd::{Command, cargo_bin_cmd};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";
const REFUSED: &str = "schema validation refused";

struct Run {
    code: Option<i32>,
    report: String,
}

/// Lints `doc` with `schema` found through a discovered config; a killed run has no code.
fn lint(schema: &Value, doc: &str) -> Run {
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
    Run {
        code: output.status.code(),
        report: String::from_utf8_lossy(&output.stdout)
            .chars()
            .take(2000)
            .collect(),
    }
}

#[track_caller]
fn assert_accepted(run: &Run) {
    assert!(!run.report.contains("refused"), "{}", run.report);
    assert_eq!(run.code, Some(0), "{}", run.report);
}

#[track_caller]
fn assert_refused(run: &Run, because: &str) {
    assert!(
        run.report.contains(REFUSED) && run.report.contains(because),
        "expected a refusal ({because}), got code {:?}: {}",
        run.code,
        run.report
    );
    assert_eq!(run.code, Some(2), "{}", run.report);
}

/// The tagged union of the issue; `all_of` puts the `$ref` base under `allOf`.
fn union(all_of: bool) -> Value {
    let node = json!({"$ref": "#/$defs/n"});
    let mut union = json!({
        "oneOf": [{"$ref": "#/$defs/row"}, {"$ref": "#/$defs/text"}],
        "unevaluatedProperties": false
    });
    if all_of {
        union["allOf"] = json!([{"$ref": "#/$defs/base"}]);
    } else {
        union["$ref"] = json!("#/$defs/base");
    }
    json!({
        "$schema": DRAFT,
        "$ref": "#/$defs/n",
        "$defs": {
            "base": {"type": "object", "required": ["kind"], "properties": {"kind": {"type": "string"}}},
            "row": {"properties": {"kind": {"const": "row"}, "l": node, "m": node, "r": node}, "required": ["l"]},
            "text": {"properties": {"kind": {"const": "text"}, "text": {"type": "string"}}, "required": ["text"]},
            "n": union
        }
    })
}

/// A block mapping of rows `depth` levels deep, each with `fan` children.
fn tree(depth: usize, fan: usize) -> String {
    fn write(out: &mut String, indent: usize, depth: usize, fan: usize) {
        let pad = " ".repeat(indent);
        if depth == 0 {
            writeln!(out, "{pad}kind: text\n{pad}text: x").unwrap();
            return;
        }
        writeln!(out, "{pad}kind: row").unwrap();
        for key in ["l", "r", "m"].into_iter().take(fan) {
            writeln!(out, "{pad}{key}:").unwrap();
            write(out, indent + 2, depth - 1, fan);
        }
    }
    let mut out = String::new();
    write(&mut out, 0, depth, fan);
    out
}

/// `levels` of `unevaluatedProperties` and `allOf` around a list of integers.
fn exponential_nest(levels: usize) -> Value {
    let mut inner = json!({"properties": {"a": {"items": {"type": "integer"}}}});
    for _ in 0..levels {
        inner = json!({"unevaluatedProperties": {}, "allOf": [inner]});
    }
    inner["$schema"] = DRAFT.into();
    inner
}

/// The read-free repeated conditions of the critic: `conditions` under `not`, then `parts`
/// conditions whose contributions `unevaluatedProperties` repeats on every item.
fn repeated_conditions(conditions: usize, parts: usize) -> Value {
    let any_of: Vec<Value> = (0..conditions)
        .map(|_| json!({"if": false, "then": true, "else": false}))
        .collect();
    let all_of: Vec<Value> = (0..parts)
        .map(|i| {
            let mut properties = serde_json::Map::new();
            properties.insert(format!("p{i}"), Value::Bool(true));
            json!({"if": {"$comment": i.to_string(), "allOf": [true]}, "else": {"properties": properties}})
        })
        .collect();
    json!({"$schema": DRAFT, "items": {
        "unevaluatedProperties": {"minLength": 0},
        "if": {"not": {"anyOf": any_of}},
        "then": {"allOf": all_of}
    }})
}

#[test]
fn a_union_of_depth_11_and_fan_out_2_is_accepted() {
    assert_accepted(&lint(&union(false), &tree(11, 2)));
}

#[test]
fn a_union_with_the_base_under_all_of_of_depth_10_is_accepted() {
    assert_accepted(&lint(&union(true), &tree(10, 2)));
}

#[test]
fn a_union_chain_of_depth_20_is_accepted() {
    assert_accepted(&lint(&union(false), &tree(20, 1)));
}

/// Within the budget the verdict is known: the refusal names the mismatch, not the budget.
#[test]
fn an_invalid_document_within_the_meter_is_refused_as_a_mismatch() {
    let invalid = tree(11, 2).replacen("text: x", "text: 1", 1);
    assert_refused(
        &lint(&union(false), &invalid),
        "the file does not match the schema, and listing why needs more than",
    );
}

/// Guard: passes before the change.
#[test]
fn an_exponential_nest_stays_refused() {
    let integers: Vec<String> = (0..20_000).map(|i| i.to_string()).collect();
    let doc = format!("a: [{}]\n", integers.join(","));
    for levels in [12, 24] {
        assert_refused(
            &lint(&exponential_nest(levels), &doc),
            "schema applications",
        );
    }
}

/// Guard: passes before the change. Reads alone do not bound the work of these schemas.
#[test]
fn repeated_read_free_conditions_stay_refused() {
    let doc = "- {}\n".repeat(3889);
    for conditions in [100, 1000] {
        assert_refused(
            &lint(&repeated_conditions(conditions, 64), &doc),
            "schema applications",
        );
    }
}

/// Guard: passes before the change. No read is ever made, so only the unit taken for each
/// document root can stop the file.
#[test]
fn a_hundred_thousand_documents_without_a_read_are_refused() {
    let all_of: Vec<Value> = (0..2400)
        .map(|_| json!({"if": false, "then": false, "else": true}))
        .collect();
    let schema = json!({"$schema": DRAFT, "allOf": all_of});
    assert_refused(
        &lint(&schema, &"--- 0\n".repeat(100_000)),
        "schema applications",
    );
}

/// Guard: passes before the change.
#[test]
fn a_document_without_a_json_form_is_never_accepted_over_the_static_limit() {
    let doc = format!("{}---\nkind: text\ntext: .nan\n", tree(11, 2));
    let run = lint(&union(false), &doc);
    assert_eq!(run.code, Some(2), "{}", run.report);
    assert!(run.report.contains(REFUSED), "{}", run.report);
}
