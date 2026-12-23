//! Acceptance tests: what a discovered schema with `unevaluated*` walks is charged for (#888).

use assert_cmd::{Command, cargo_bin_cmd};
use serde_json::{Map, Value, json};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";
const REFUSED: &str = "schema validation refused";
const SCANNED: &str = "bytes scanned by pattern, format and other length-dependent checks";
const APPLICATIONS: &str = "schema applications";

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
        .timeout(Duration::from_secs(120))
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

/// The tagged union of #888; `all_of` puts the `$ref` base under `allOf`.
fn union(all_of: bool) -> Value {
    let node = json!({"$ref": "#/$defs/n"});
    let base = json!({"$ref": "#/$defs/base"});
    let mut union = json!({
        "oneOf": [{"$ref": "#/$defs/row"}, {"$ref": "#/$defs/text"}],
        "unevaluatedProperties": false
    });
    if all_of {
        union["allOf"] = json!([base]);
    } else {
        union["$ref"] = base["$ref"].clone();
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

/// Array items under `outer` `allOf` levels that each close their object with
/// `unevaluatedProperties`, around `closed` closed `$ref` levels and `plain` plain ones.
fn chain(outer: usize, closed: usize, plain: usize) -> Value {
    let mut defs = Map::new();
    for i in 0..plain {
        let mut level = json!({"properties": {}, "$ref": format!("#/$defs/m{}", i + 1)});
        level["properties"][format!("q{i}")] = json!({});
        defs.insert(format!("m{i}"), level);
    }
    defs.insert(format!("m{plain}"), json!({}));
    for i in 0..closed {
        let next = if i + 1 == closed {
            "m0".to_owned()
        } else {
            format!("d{}", i + 1)
        };
        defs.insert(
            format!("d{i}"),
            json!({"unevaluatedProperties": {}, "$ref": format!("#/$defs/{next}")}),
        );
    }
    let mut items = json!({"$ref": "#/$defs/d0"});
    for _ in 0..outer {
        items = json!({"unevaluatedProperties": {}, "allOf": [items]});
    }
    json!({"$schema": DRAFT, "items": items, "$defs": defs})
}

#[track_caller]
fn assert_union_accepted(depth: usize, fan: usize) {
    for all_of in [false, true] {
        assert_accepted(&lint(&union(all_of), &tree(depth, fan)));
    }
}

#[test]
fn test_lint_accepts_tagged_union_depth_8_fan_out_2() {
    assert_union_accepted(8, 2);
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_tagged_union_depth_6_fan_out_3() {
    assert_union_accepted(6, 3);
}

#[test]
fn test_lint_accepts_tagged_union_chain_of_depth_14() {
    assert_union_accepted(14, 1);
}

/// Depth 11 is accepted through the read meter (#895); at depth 12 the scans are over their budget.
#[test]
fn test_lint_refuses_tagged_union_depth_12_fan_out_2() {
    assert_refused(&lint(&union(false), &tree(12, 2)), APPLICATIONS);
}

/// Guard: passes before the change. Ten objects make about 9 million marking visits.
#[test]
fn test_lint_refuses_marking_visits_of_followed_refs() {
    assert_refused(
        &lint(&chain(4, 40, 400), &"- {}\n".repeat(10)),
        APPLICATIONS,
    );
}

#[test]
fn test_lint_refuses_wide_mapping_under_marking_walks_by_scanned_bytes() {
    let mut doc = String::from("- k0: 1\n");
    for i in 1..100_000 {
        writeln!(doc, "  k{i}: 1").unwrap();
    }
    assert_refused(&lint(&chain(0, 5, 400), &doc), SCANNED);
}

/// 100 conditions checked once per `dependentSchemas` part: 6164 applications per object.
fn condition_per_part() -> Value {
    let parts: Map<String, Value> = (0..60).map(|i| (format!("d{i}"), json!({}))).collect();
    json!({
        "$schema": DRAFT,
        "items": {
            "if": {"allOf": vec![json!({}); 100]},
            "then": {"dependentSchemas": parts},
            "anyOf": [true],
            "unevaluatedProperties": false
        }
    })
}

/// 8500 objects need more than 52 million applications.
#[test]
fn test_lint_refuses_condition_checked_once_per_part() {
    assert_refused(
        &lint(&condition_per_part(), &"- {}\n".repeat(8500)),
        APPLICATIONS,
    );
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_condition_checked_once_per_part_within_budget() {
    assert_accepted(&lint(&condition_per_part(), &"- {}\n".repeat(1000)));
}
