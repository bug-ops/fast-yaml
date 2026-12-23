//! Holdout acceptance tests: the charge of marking walks (#888).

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

/// Depth 22 is accepted through the read meter, at about 2 000 reads (#895); at depth 23 the scans
/// are over their budget.
#[test]
fn test_lint_refuses_tagged_union_chain_of_depth_23() {
    for all_of in [false, true] {
        assert_refused(&lint(&union(all_of), &tree(23, 1)), APPLICATIONS);
    }
}

/// Guard: passes before the change. The stack of active visits is 3000 deep.
#[test]
fn test_lint_refuses_deep_stack_of_marking_visits() {
    assert_refused(&lint(&chain(4, 1, 3000), &"- {}\n".repeat(8)), APPLICATIONS);
}

/// Every visit of a marking walk hashes the 1 MiB name.
#[test]
fn test_lint_refuses_long_member_name_under_marking_walks_by_scanned_bytes() {
    let doc = format!("- ? {}\n  : 1\n", "k".repeat(1 << 20));
    assert_refused(&lint(&chain(0, 60, 400), &doc), SCANNED);
}
