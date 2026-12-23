//! Acceptance tests: ids embedded in referenced files (#942) and repeated ids (#943).
#![cfg(feature = "schema")]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use fast_yaml_linter::{LintConfig, Linter, Schema, SchemaError, SchemaFile};
use tempfile::TempDir;

const DUP: &str = "https://example.test/dup";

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

fn messages(schema: Schema, document: &str) -> Vec<String> {
    Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)))
        .lint(document)
        .unwrap()
        .into_iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "schema")
        .map(|diagnostic| diagnostic.message.into_owned())
        .collect()
}

fn refusal(dir: &Path) -> String {
    load(dir).map(|_| ()).unwrap_err().to_string()
}

/// The reproduction of #942.
const ROOT_942: &str = r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","allOf":[{"$ref":"c.json"}],"properties":{"v":{"$ref":"https://example.test/dup"}}}"#;
const EMBEDDING_942: &str = r#"{"$defs":{"d":{"$id":"https://example.test/dup","type":"string"}}}"#;

#[test]
fn a_root_ref_to_an_id_embedded_in_a_referenced_file_resolves() {
    let dir = write(&[("s.json", ROOT_942), ("c.json", EMBEDDING_942)]);
    for _ in 0..30 {
        let found = messages(load(dir.path()).unwrap(), "v: 1\n");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("\"string\""), "{found:?}");
    }
    assert_eq!(
        messages(load(dir.path()).unwrap(), "v: x\n"),
        Vec::<String>::new()
    );
}

#[test]
fn a_discovered_schema_resolves_an_embedded_id_too() {
    let dir = write(&[("s.json", ROOT_942), ("c.json", EMBEDDING_942)]);
    let schema = SchemaFile::new(dir.path().join("s.json"))
        .confined_to(dir.path())
        .load()
        .unwrap();
    assert_eq!(messages(schema, "v: 1\n").len(), 1);
}

/// Guard: passes before the change.
#[test]
fn an_absent_id_is_still_refused_and_named() {
    let dir = write(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"c.json"}],"properties":{"v":{"$ref":"https://example.test/absent"}}}"#,
        ),
        ("c.json", EMBEDDING_942),
    ]);
    let message = refusal(dir.path());
    assert!(message.contains("https://example.test/absent"), "{message}");
}

/// Guard: passes before the change.
#[test]
fn a_reference_outside_the_schema_directory_is_still_refused() {
    let outer = write(&[("outside.json", "{}")]);
    let dir = outer.path().join("schemas");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("s.json"),
        r#"{"allOf":[{"$ref":"c.json"},{"$ref":"../outside.json"}],"properties":{"v":{"$ref":"https://example.test/dup"}}}"#,
    )
    .unwrap();
    fs::write(dir.join("c.json"), EMBEDDING_942).unwrap();
    let message = refusal(&dir);
    assert!(message.contains("inside the schema directory"), "{message}");
}

/// Guard: passes before the change.
#[test]
fn heavy_patterns_of_a_referenced_file_are_refused_when_an_embedded_id_is_needed() {
    let patterns: Vec<String> = (0..2000)
        .map(|i| format!(r#""p{i}":{{"pattern":"^[a-z]{{3000}}{i:x}$"}}"#))
        .collect();
    let heavy = format!(
        r#"{{"properties":{{{}}},"$defs":{{"d":{{"$id":"{DUP}","type":"string"}}}}}}"#,
        patterns.join(",")
    );
    let dir = write(&[("s.json", ROOT_942), ("c.json", &heavy)]);
    let error = SchemaFile::new(dir.path().join("s.json"))
        .confined_to(dir.path())
        .load()
        .map(|_| ())
        .unwrap_err();
    assert!(
        matches!(&error, SchemaError::Costly { reason, .. } if reason.contains("to compile")),
        "{error}"
    );
}

/// Reproduction 1 of #943: one file, no reference to another one.
#[test]
fn one_file_declaring_an_id_twice_with_different_schemas_is_refused() {
    let dir = write(&[(
        "s.json",
        r#"{"$defs":{"a":{"$id":"https://example.test/dup","type":"string"},"b":{"$id":"https://example.test/dup","type":"integer"}},"properties":{"v":{"$ref":"https://example.test/dup"}}}"#,
    )]);
    let expected = format!(
        "id '{DUP}' is declared twice in '{}' with different schemas",
        dir.path().canonicalize().unwrap().join("s.json").display()
    );
    let found: BTreeSet<String> = (0..100).map(|_| refusal(dir.path())).collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    let message = found.first().unwrap();
    assert!(message.contains(&expected), "{message}");
}

/// Guard: passes before the change.
#[test]
fn identical_copies_in_one_file_and_in_two_are_accepted() {
    let copy = r#"{"$id":"https://example.test/dup","type":"string"}"#;
    let file = format!(r#"{{"$defs":{{"a":{copy},"b":{copy}}}}}"#);
    let dir = write(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"a.json"},{"$ref":"b.json"}]}"#,
        ),
        ("a.json", &file),
        ("b.json", &file),
    ]);
    load(dir.path()).unwrap();
}

/// Reproduction 2 of #943: the copies are kept, and the message no longer depends on which one.
#[test]
fn reordered_copies_are_accepted_with_one_message_text() {
    let dir = write(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"a.json"},{"$ref":"b.json"},{"$ref":"https://example.test/dup"}]}"#,
        ),
        (
            "a.json",
            r#"{"$defs":{"d":{"$id":"https://example.test/dup","not":{"type":"object","minProperties":1}}}}"#,
        ),
        (
            "b.json",
            r#"{"$defs":{"d":{"not":{"minProperties":1,"type":"object"},"$id":"https://example.test/dup"}}}"#,
        ),
    ]);
    let found: BTreeSet<Vec<String>> = (0..100)
        .map(|_| messages(load(dir.path()).unwrap(), "v: 1\n"))
        .collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    let text = found.first().unwrap().join("\n");
    assert!(
        text.contains(r#"{"minProperties":1,"type":"object"}"#),
        "{text}"
    );
}

/// The layout of #943 the critic found refused in 0.9.0: a relative `$id` reached by pointer
/// belongs to the base of the `$id` above it.
#[test]
fn relative_ids_under_two_bases_reached_by_pointer_are_accepted() {
    let file = |key: &str, member: &str, kind: &str| {
        format!(
            r##"{{"properties":{{"{key}":{{"$ref":"#/components/{member}/b"}}}},"components":{{"{member}":{{"$id":"https://{member}.test/","b":{{"$id":"b","type":"{kind}"}}}}}}}}"##
        )
    };
    let dir = write(&[
        (
            "s.json",
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","allOf":[{"$ref":"a.json"},{"$ref":"c.json"}]}"#,
        ),
        ("a.json", &file("v", "a", "string")),
        ("c.json", &file("w", "c", "integer")),
    ]);
    for _ in 0..30 {
        assert_eq!(
            messages(load(dir.path()).unwrap(), "v: x\nw: 1\n"),
            Vec::<String>::new()
        );
    }
}
