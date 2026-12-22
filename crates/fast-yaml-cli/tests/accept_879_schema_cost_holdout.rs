//! Holdout acceptance tests for the discovered-schema cost (#878, #879, #881).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::time::{Duration, Instant};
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
        report: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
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

fn repeated(draft: &str, subschema: &str, count: usize) -> String {
    format!(
        r#"{{"$schema":"{draft}","properties":{{"v":{{"allOf":[{}]}}}}}}"#,
        vec![subschema; count].join(",")
    )
}

#[test]
fn test_lint_refuses_content_media_type_on_long_string() {
    let schema = repeated(DRAFT_07, r#"{"contentMediaType":"application/json"}"#, 1000);
    let doc = format!("v: '\"{}\"'\n", "a".repeat(MIB));
    assert_refused(&lint(&schema, &doc), SCANNED);
}

/// A bound between a quarter of the byte length and the byte length: only counting the code
/// points decides it.
#[test]
fn test_lint_refuses_min_length_on_long_string() {
    let schema = repeated(DRAFT_2020, r#"{"minLength":500000}"#, 1000);
    let doc = format!("v: {}\n", "a".repeat(MIB));
    assert_refused(&lint(&schema, &doc), SCANNED);
}

/// Guard: the byte length alone decides this bound, so nothing is scanned.
#[test]
fn test_lint_accepts_min_length_decided_by_byte_length() {
    let schema = repeated(DRAFT_2020, r#"{"minLength":1}"#, 1000);
    let doc = format!("v: {}\n", "a".repeat(MIB));
    let run = lint(&schema, &doc);
    assert_eq!(run.code, Some(0), "{}", run.report);
}

#[test]
fn test_lint_refuses_string_enum_on_long_string() {
    let text = "a".repeat(MIB);
    let references = vec![r##"{"$ref":"#/definitions/c"}"##; 1000].join(",");
    let schema = format!(
        r#"{{"$schema":"{DRAFT_07}","definitions":{{"c":{{"enum":["{text}","x"]}}}},"properties":{{"v":{{"allOf":[{references}]}}}}}}"#
    );
    assert_refused(&lint(&schema, &format!("v: {text}\n")), SCANNED);
}

#[test]
fn test_lint_refuses_nested_unevaluated_over_recursive_leaf() {
    let mut schema = r##"{"$ref":"#/$defs/leaf"}"##.to_owned();
    for _ in 0..12 {
        schema = format!(r#"{{"unevaluatedProperties":{{}},"allOf":[{schema}]}}"#);
    }
    let schema = format!(
        r##"{{"$schema":"{DRAFT_2020}","$defs":{{"leaf":{{"properties":{{"a":{{"pattern":"^[a-z]*$"}},"child":{{"$ref":"#/$defs/leaf"}}}}}}}},{}"##,
        &schema[1..]
    );
    let doc = format!("a: {}\n", "a".repeat(16 * 1024));
    assert_refused(&lint(&schema, &doc), REFUSED);
}

#[test]
fn test_lint_accepts_larger_unicode_word_boundary_pattern() {
    let schema = r#"{"properties":{"v":{"pattern":"\\b\\p{Lu}\\p{Ll}+\\b"}}}"#;
    let run = lint(schema, "v: Héllo\n");
    assert_eq!(run.code, Some(0), "{}", run.report);
}

/// Guard: passes before the change. A nest of `properties` alone stays linear in depth.
#[test]
fn test_lint_accepts_deep_unevaluated_properties_without_in_place_applicators() {
    let mut schema = r#"{"type":"object"}"#.to_owned();
    let mut doc = "{}".to_owned();
    for _ in 0..40 {
        schema = format!(r#"{{"properties":{{"a":{schema}}},"unevaluatedProperties":false}}"#);
        doc = format!("{{a: {doc}}}");
    }
    let run = lint(&schema, &doc);
    assert_eq!(run.code, Some(0), "{}", run.report);
}

/// Guard: passes before the change. Shared `$ref` targets double the in-place paths per level,
/// so a mode scan without a bound would take a minute.
#[test]
fn test_lint_refuses_shared_ref_closure_quickly() {
    let mut defs = String::from(r#""d26":{}"#);
    for i in 0..26 {
        let next = format!(r##"{{"$ref":"#/$defs/d{}"}}"##, i + 1);
        write!(defs, r#","d{i}":{{"allOf":[{next},{next}]}}"#).unwrap();
    }
    let schema = format!(
        r##"{{"$schema":"{DRAFT_2020}","$defs":{{{defs}}},"$ref":"#/$defs/d0","unevaluatedProperties":false}}"##
    );
    let started = Instant::now();
    let run = lint(&schema, "a: 1\n");
    assert!(
        run.report.contains("refused"),
        "{:?}: {}",
        run.code,
        run.report
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
