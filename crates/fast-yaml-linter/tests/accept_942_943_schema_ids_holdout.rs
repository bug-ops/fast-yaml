//! Holdout tests: ids of schema files (#942, #943).
#![cfg(feature = "schema")]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fast_yaml_linter::{LintConfig, Linter, Schema, SchemaError};
use tempfile::TempDir;

fn write(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn load(dir: &Path) -> Result<Schema, SchemaError> {
    Schema::load(&dir.join("s.json"))
}

fn errors(schema: Schema, document: &str) -> usize {
    Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)))
        .lint(document)
        .unwrap()
        .into_iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "schema")
        .count()
}

#[test]
fn an_id_embedded_in_a_draft_7_file_resolves() {
    let dir = write(&[
        (
            "s.json",
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","allOf":[{"$ref":"c.json"}],"properties":{"v":{"$ref":"https://example.test/old"}}}"#,
        ),
        (
            "c.json",
            r#"{"$schema":"http://json-schema.org/draft-07/schema#","definitions":{"d":{"$id":"https://example.test/old","type":"string"}}}"#,
        ),
    ]);
    assert_eq!(errors(load(dir.path()).unwrap(), "v: 1\n"), 1);
}

#[test]
fn files_that_refer_to_each_others_embedded_ids_resolve() {
    let dir = write(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"a.json"},{"$ref":"b.json"}],"properties":{"v":{"$ref":"https://example.test/a"}}}"#,
        ),
        (
            "a.json",
            r#"{"$defs":{"d":{"$id":"https://example.test/a","type":"object","properties":{"n":{"$ref":"https://example.test/b"}}}}}"#,
        ),
        (
            "b.json",
            r#"{"$defs":{"d":{"$id":"https://example.test/b","type":"object","properties":{"n":{"$ref":"https://example.test/a"}}}}}"#,
        ),
    ]);
    let schema = load(dir.path()).unwrap();
    assert_eq!(errors(schema, "v: {n: {n: {n: 1}}}\n"), 1);
}

#[test]
fn a_referenced_file_declaring_an_id_twice_is_refused_and_named() {
    let dir = write(&[
        ("s.json", r#"{"allOf":[{"$ref":"a.json"}]}"#),
        (
            "a.json",
            r#"{"$defs":{"a":{"$id":"urn:example:twice","type":"string"},"b":{"$id":"urn:example:twice","type":"integer"}}}"#,
        ),
    ]);
    let message = load(dir.path()).map(|_| ()).unwrap_err().to_string();
    let file = dir.path().canonicalize().unwrap().join("a.json");
    let expected = format!(
        "id 'urn:example:twice' is declared twice in '{}' with different schemas",
        file.display()
    );
    assert!(message.contains(&expected), "{message}");
}

/// Guard: passes before the change. The same two bases within one file.
#[test]
fn relative_ids_under_two_bases_of_one_file_are_accepted() {
    let dir = write(&[(
        "s.json",
        r##"{"properties":{"v":{"$ref":"#/components/a/b"},"w":{"$ref":"#/components/c/b"}},"components":{"a":{"$id":"https://a.test/","b":{"$id":"b","type":"string"}},"c":{"$id":"https://c.test/","b":{"$id":"b","type":"integer"}}}}"##,
    )]);
    assert_eq!(errors(load(dir.path()).unwrap(), "v: x\nw: 1\n"), 0);
}

/// Guard: passes before the change. Resolving one long `$id` once per pointer is quadratic.
#[test]
fn many_pointers_across_one_long_id_below_the_root_stay_linear() {
    let id = "x".repeat(1 << 20);
    let mut members = String::new();
    let mut refs = String::new();
    for i in 0..2000 {
        write!(members, r#","p{i}":{{}}"#).unwrap();
        write!(refs, r##",{{"$ref":"#/components/a/p{i}"}}"##).unwrap();
    }
    let schema = format!(
        r#"{{"components":{{"a":{{"$id":"https://a.test/{id}"{members}}}}},"allOf":[true{refs}]}}"#
    );
    let dir = write(&[("s.json", &schema)]);
    let json: serde_json::Value = serde_json::from_str(&schema).unwrap();
    let started = Instant::now();
    jsonschema::validator_for(&json).unwrap();
    let compiled = started.elapsed();
    let started = Instant::now();
    load(dir.path()).unwrap();
    let loaded = started.elapsed();
    assert!(
        loaded <= compiled * 3 + Duration::from_secs(5),
        "loading took {loaded:?}, compiling {compiled:?}"
    );
}
