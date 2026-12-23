//! Holdout tests: the refusal of an `$id` that only a JSON pointer leads to (#952).
#![cfg(feature = "schema")]

use std::fs;

use fast_yaml_linter::SchemaFile;
use tempfile::TempDir;

fn write(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn refusal(files: &[(&str, &str)]) -> String {
    let dir = write(files);
    SchemaFile::new(dir.path().join("s.json"))
        .confined_to(dir.path())
        .load()
        .map(|_| ())
        .unwrap_err()
        .to_string()
}

#[test]
fn test_load_explains_a_relative_id_of_a_confined_schema() {
    let message = refusal(&[
        (
            "s.json",
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","allOf":[{"$ref":"b.json"},{"$ref":"pointed"}]}"#,
        ),
        (
            "b.json",
            r##"{"properties":{"p":{"$ref":"#/components/x"}},"components":{"x":{"$id":"pointed","type":"object"}}}"##,
        ),
    ]);
    for part in ["b.json", "JSON pointer", "$defs", "pointed"] {
        assert!(message.contains(part), "no {part:?} in: {message}");
    }
}

/// Guard: passes before the change. Nothing points into the subschema, so the id is never seen.
#[test]
fn test_load_keeps_the_generic_text_for_an_id_nothing_points_at() {
    let message = refusal(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"b.json"},{"$ref":"https://example.test/unseen"}]}"#,
        ),
        (
            "b.json",
            r#"{"components":{"x":{"$id":"https://example.test/unseen","type":"object"}}}"#,
        ),
    ]);
    assert!(message.contains("https://example.test/unseen"), "{message}");
    assert!(!message.contains("JSON pointer"), "{message}");
}
