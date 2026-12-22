//! Acceptance tests: the work a discovered-config schema is charged for (#878, #879, #881).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;
use tempfile::TempDir;

const MIB: usize = 1 << 20;
const DRAFT_07: &str = "http://json-schema.org/draft-07/schema#";
const DRAFT_2020: &str = "https://json-schema.org/draft/2020-12/schema";
const REFUSED: &str = "schema validation refused";
const SCANNED: &str = "bytes scanned by pattern, format and other length-dependent checks";

struct Run {
    code: Option<i32>,
    report: String,
}

/// Lints `doc` with `schema` found through a discovered config; a killed run has no code.
fn lint(schema: &str, doc: &str) -> Run {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("s.json"), schema).unwrap();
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

#[track_caller]
fn assert_validated(run: &Run, code: i32) {
    assert!(!run.report.contains("refused"), "{}", run.report);
    assert_eq!(run.code, Some(code), "{}", run.report);
}

/// `count` copies of `subschema` applied to the property `v`.
fn repeated(draft: &str, subschema: &str, count: usize) -> String {
    format!(
        r#"{{"$schema":"{draft}","properties":{{"v":{{"allOf":[{}]}}}}}}"#,
        vec![subschema; count].join(",")
    )
}

fn long_string() -> String {
    format!("v: {}\n", "a".repeat(MIB))
}

#[test]
fn test_lint_refuses_format_email_on_long_string() {
    let schema = repeated(DRAFT_07, r#"{"format":"email"}"#, 1000);
    assert_refused(&lint(&schema, &long_string()), SCANNED);
}

#[test]
fn test_lint_refuses_format_uri_on_long_string() {
    let schema = repeated(DRAFT_07, r#"{"format":"uri"}"#, 1000);
    assert_refused(&lint(&schema, &long_string()), SCANNED);
}

#[test]
fn test_lint_refuses_format_regex_on_long_string() {
    let schema = repeated(DRAFT_07, r#"{"format":"regex"}"#, 1000);
    assert_refused(&lint(&schema, &long_string()), SCANNED);
}

#[test]
fn test_lint_refuses_content_encoding_on_long_string() {
    let schema = repeated(DRAFT_07, r#"{"contentEncoding":"base64"}"#, 1000);
    assert_refused(&lint(&schema, &long_string()), SCANNED);
}

#[test]
fn test_lint_refuses_string_const_on_long_string() {
    let text = "a".repeat(MIB);
    let references = vec![r##"{"$ref":"#/definitions/c"}"##; 1000].join(",");
    let schema = format!(
        r#"{{"$schema":"{DRAFT_07}","definitions":{{"c":{{"const":"{text}"}}}},"properties":{{"v":{{"allOf":[{references}]}}}}}}"#
    );
    assert_refused(&lint(&schema, &format!("v: {text}\n")), SCANNED);
}

#[test]
fn test_lint_refuses_unique_items_on_large_array() {
    let schema = repeated(DRAFT_07, r#"{"uniqueItems":true}"#, 1000);
    let mut doc = String::from("v:\n");
    for i in 0..2000 {
        writeln!(doc, "- s{i:0>511}").unwrap();
    }
    assert_refused(&lint(&schema, &doc), SCANNED);
}

/// `levels` of `unevaluatedProperties` + `allOf` around `inner`.
fn nested_unevaluated(mut inner: String, levels: usize) -> String {
    for _ in 0..levels {
        inner = format!(r#"{{"unevaluatedProperties":{{}},"allOf":[{inner}]}}"#);
    }
    inner
}

/// Twelve nested levels around a `$ref` to `leaf`.
fn nest_over_ref(leaf: &str) -> String {
    let nest = nested_unevaluated(r##"{"$ref":"#/$defs/leaf"}"##.to_owned(), 12);
    format!(
        r#"{{"$schema":"{DRAFT_2020}","$defs":{{"leaf":{leaf}}},{}"#,
        &nest[1..]
    )
}

fn integers(count: usize) -> String {
    let items: Vec<String> = (0..count).map(|i| i.to_string()).collect();
    format!("a: [{}]\n", items.join(", "))
}

#[test]
fn test_lint_refuses_nested_unevaluated_over_ref_items() {
    let schema = nest_over_ref(r#"{"properties":{"a":{"items":{"type":"integer","minimum":0}}}}"#);
    assert_refused(&lint(&schema, &integers(2000)), "schema applications");
}

#[test]
fn test_lint_refuses_nested_unevaluated_over_ref_pattern() {
    let schema = nest_over_ref(r#"{"properties":{"a":{"pattern":"^[a-z]*$"}}}"#);
    let doc = format!("a: {}\n", "a".repeat(16 * 1024));
    assert_refused(&lint(&schema, &doc), REFUSED);
}

#[test]
fn test_lint_refuses_nested_unevaluated_over_inline_member() {
    let schema = nested_unevaluated(
        r#"{"properties":{"a":{"items":{"type":"integer","minimum":0}}}}"#.to_owned(),
        12,
    );
    assert_refused(&lint(&schema, &integers(3000)), "schema applications");
}

/// 4000 keys of 256 bytes, the document of the issue's reproductions.
fn long_keys() -> String {
    let mut doc = String::new();
    for i in 0..4000 {
        writeln!(doc, "x{i:0>255}: 1").unwrap();
    }
    doc
}

fn hundred_patterns() -> String {
    let patterns: Vec<String> = (0..100)
        .map(|i| format!(r#""^y{i}[a-z]*$":{{}}"#))
        .collect();
    format!(r#"{{"patternProperties":{{{}}}}}"#, patterns.join(","))
}

#[test]
fn test_lint_refuses_issue_878_plain_nest() {
    let schema = nested_unevaluated(r#"{"type":"object"}"#.to_owned(), 12);
    assert_refused(&lint(&schema, &long_keys()), REFUSED);
}

#[test]
fn test_lint_refuses_issue_878_pattern_properties_nest() {
    let schema = nested_unevaluated(hundred_patterns(), 12);
    assert_refused(&lint(&schema, &long_keys()), REFUSED);
}

#[test]
fn test_lint_refuses_issue_878_twenty_levels() {
    let schema = nested_unevaluated(hundred_patterns(), 20);
    assert_refused(&lint(&schema, &long_keys()), REFUSED);
}

#[test]
fn test_lint_refuses_nested_unevaluated_over_set() {
    let schema = nested_unevaluated(r#"{"type":"object"}"#.to_owned(), 12);
    let mut doc = String::from("--- !!set\n");
    for i in 0..4000 {
        writeln!(doc, "? x{i:0>255}").unwrap();
    }
    assert_refused(&lint(&schema, &doc), REFUSED);
}

#[test]
fn test_lint_accepts_unicode_word_boundary_pattern() {
    let schema = r#"{"properties":{"v":{"type":"string","pattern":"^[\\p{L}]+\\b"}}}"#;
    assert_validated(&lint(schema, "v: héllo\n"), 0);
    let invalid = lint(schema, "v: '123'\n");
    assert_validated(&invalid, 2);
    assert!(invalid.report.contains("(schema)"), "{}", invalid.report);
}

#[test]
fn test_lint_charges_unicode_word_boundary_pattern_by_length() {
    let schema = repeated(DRAFT_2020, r#"{"pattern":"^[\\p{L}]+\\b"}"#, 100);
    let doc = format!("v: {}\n", "é".repeat(MIB / 2));
    assert_refused(&lint(&schema, &doc), SCANNED);
}

/// Types that extend a `$ref`ed base and close it with `unevaluatedProperties`.
fn recursive_types(types: usize) -> String {
    let mut defs = Vec::new();
    for i in 0..types {
        let mut properties = vec![
            format!(r#""b{i}_name":{{"type":"string","pattern":"^[a-z]+$"}}"#),
            format!(
                r##""list":{{"type":"array","items":{{"$ref":"#/$defs/t{}"}}}}"##,
                (i + 1) % types
            ),
        ];
        properties.extend((0..types).map(|j| format!(r##""c{j}":{{"$ref":"#/$defs/t{j}"}}"##)));
        defs.push(format!(
            r#""b{i}":{{"type":"object","properties":{{{}}}}}"#,
            properties.join(",")
        ));
        let base = format!(r##""$ref":"#/$defs/b{i}""##);
        let own = if i % 2 == 0 {
            format!(r#""allOf":[{{{base}}}]"#)
        } else {
            base
        };
        defs.push(format!(r#""t{i}":{{{own},"unevaluatedProperties":false}}"#));
    }
    format!(
        r##"{{"$schema":"{DRAFT_2020}","$ref":"#/$defs/t0","$defs":{{{}}}}}"##,
        defs.join(",")
    )
}

/// Writes the block mapping of a tree of those types; `stray` adds an unknown key to every node.
fn tree(out: &mut String, indent: usize, kind: usize, shape: &Tree) {
    let pad = " ".repeat(indent);
    writeln!(out, "{pad}b{kind}_name: abc").unwrap();
    if shape.stray {
        writeln!(out, "{pad}stray: 1").unwrap();
    }
    if indent / 2 >= shape.depth {
        return;
    }
    for child in 0..shape.fan.min(shape.types) {
        writeln!(out, "{pad}c{child}:").unwrap();
        tree(out, indent + 2, child, shape);
    }
    writeln!(out, "{pad}list:").unwrap();
    for _ in 0..shape.fan {
        writeln!(out, "{pad}-").unwrap();
        tree(out, indent + 2, (kind + 1) % shape.types, shape);
    }
}

struct Tree {
    types: usize,
    depth: usize,
    fan: usize,
    stray: bool,
}

fn document(shape: &Tree) -> String {
    let mut out = String::new();
    tree(&mut out, 0, 0, shape);
    out
}

/// Guard: passes before the change.
#[test]
fn test_lint_accepts_recursive_unevaluated_types() {
    for (types, depth, fan) in [(1, 10, 2), (4, 6, 4), (8, 5, 5)] {
        let shape = Tree {
            types,
            depth,
            fan,
            stray: false,
        };
        let run = lint(&recursive_types(types), &document(&shape));
        assert_validated(&run, 0);
    }
}

/// Guard: passes before the change.
#[test]
fn test_lint_lists_errors_of_invalid_recursive_tree() {
    let shape = Tree {
        types: 1,
        depth: 7,
        fan: 2,
        stray: true,
    };
    let run = lint(&recursive_types(1), &document(&shape));
    assert_validated(&run, 2);
    assert!(
        run.report.contains("Additional properties") || run.report.contains("stray"),
        "{}",
        run.report
    );
}

/// Guard: passes before the change. Formats stay asserted for a discovered schema.
#[test]
fn test_lint_reports_invalid_format_of_discovered_schema() {
    let schema = repeated(DRAFT_07, r#"{"format":"email"}"#, 1);
    let run = lint(&schema, "v: not-an-email\n");
    assert_validated(&run, 2);
    assert!(run.report.contains("email"), "{}", run.report);
}

/// A flow mapping of `depth` levels with a child and a list of one child at each.
fn flow_tree(depth: usize) -> String {
    if depth == 0 {
        return "{name: a}".to_owned();
    }
    let child = flow_tree(depth - 1);
    format!("{{name: a,\n c: {child},\n list: [{child}]}}")
}

/// Guard: passes before the change. Recursion through `if`/`then` under a closed object.
#[test]
fn test_lint_accepts_recursive_if_then_unevaluated() {
    let schema = format!(
        r##"{{"$schema":"{DRAFT_2020}","$ref":"#/$defs/t","$defs":{{"b":{{"properties":{{"name":{{"type":"string"}},"c":{{"$ref":"#/$defs/t"}},"list":{{"items":{{"$ref":"#/$defs/t"}}}}}}}},"t":{{"if":{{"required":["name"]}},"then":{{"$ref":"#/$defs/b"}},"unevaluatedProperties":false}}}}}}"##
    );
    let run = lint(&schema, &flow_tree(10));
    assert_eq!(run.code, Some(0), "{}", run.report);
}
