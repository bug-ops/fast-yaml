//! Acceptance tests: the refusal of an `$id` that only a JSON pointer leads to (#952).
#![cfg(feature = "schema")]

use std::fs;
use std::path::Path;

use fast_yaml_linter::{Schema, SchemaError, SchemaFile};
use tempfile::TempDir;

const ID: &str = "https://example.test/pointed";
const GENERIC: &str = "only files inside the schema directory";

fn refusal(files: &[(&str, &str)]) -> String {
    refusal_of(files, |dir| Schema::load(&dir.join("s.json")))
}

/// [`refusal`] of the schema as a discovered config names it.
fn confined_refusal(files: &[(&str, &str)]) -> String {
    refusal_of(files, |dir| {
        SchemaFile::new(dir.join("s.json")).confined_to(dir).load()
    })
}

fn refusal_of(
    files: &[(&str, &str)],
    load: impl FnOnce(&Path) -> Result<Schema, SchemaError>,
) -> String {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    load(dir.path()).map(|_| ()).unwrap_err().to_string()
}

#[track_caller]
fn assert_explains(message: &str, file: &str) {
    for part in [ID, file, "JSON pointer", "$defs"] {
        assert!(message.contains(part), "no {part:?} in: {message}");
    }
    assert!(!message.contains(GENERIC), "{message}");
}

/// The root refers to `target`; `b.json` declares [`ID`] under `components`, reached by pointer.
fn layout(dialect: &str, target: &str) -> String {
    let root =
        format!(r#"{{"$schema":"{dialect}","allOf":[{{"$ref":"b.json"}},{{"$ref":"{target}"}}]}}"#);
    let embedding = format!(
        r##"{{"$schema":"{dialect}","properties":{{"p":{{"$ref":"#/components/x"}}}},"components":{{"x":{{"$id":"{ID}","properties":{{"a":{{}}}}}}}}}}"##
    );
    refusal(&[("s.json", &root), ("b.json", &embedding)])
}

#[test]
fn test_load_explains_an_id_under_a_non_subschema_keyword_of_another_file() {
    let message = layout("https://json-schema.org/draft/2020-12/schema", ID);
    assert_explains(&message, "b.json");
}

#[test]
fn test_load_explains_a_reference_to_a_fragment_of_such_an_id() {
    let target = format!("{ID}#/properties/a");
    let message = layout("https://json-schema.org/draft/2020-12/schema", &target);
    assert_explains(&message, "b.json");
}

/// Before draft 2019-09 the subschema keyword is `definitions`, and `$defs` holds no subschema.
#[test]
fn test_load_names_definitions_for_a_draft_7_file() {
    let dialect = "http://json-schema.org/draft-07/schema#";
    let root =
        format!(r#"{{"$schema":"{dialect}","allOf":[{{"$ref":"b.json"}},{{"$ref":"{ID}"}}]}}"#);
    let embedding = format!(
        r##"{{"$schema":"{dialect}","properties":{{"p":{{"$ref":"#/$defs/x"}}}},"$defs":{{"x":{{"$id":"{ID}","type":"object"}}}}}}"##
    );
    let message = refusal(&[("s.json", &root), ("b.json", &embedding)]);
    assert_explains(&message, "b.json");
    assert!(message.contains("definitions"), "{message}");
}

#[test]
fn test_load_explains_an_id_declared_in_the_referring_file_itself() {
    let root = format!(
        r##"{{"$schema":"https://json-schema.org/draft/2020-12/schema","allOf":[{{"$ref":"#/components/x"}},{{"$ref":"{ID}"}}],"components":{{"x":{{"$id":"{ID}","type":"object"}}}}}}"##
    );
    assert_explains(&refusal(&[("s.json", &root)]), "s.json");
}

/// Guard: passes before the change. Past 4 MiB of referenced files the id of a discovered
/// schema is not looked for, so it may well be under `$defs` already.
#[test]
fn test_load_keeps_the_generic_text_when_referenced_files_exceed_4_mib() {
    let padding = "a".repeat(3 << 20);
    let embedding = format!(
        r#"{{"description":"{padding}","$defs":{{"x":{{"$id":"{ID}","type":"object"}}}}}}"#
    );
    let other = format!(r#"{{"description":"{padding}"}}"#);
    let root =
        format!(r#"{{"allOf":[{{"$ref":"{ID}"}},{{"$ref":"a.json"}},{{"$ref":"b.json"}}]}}"#);
    let message = confined_refusal(&[
        ("s.json", &root),
        ("a.json", &other),
        ("b.json", &embedding),
    ]);
    assert!(message.contains(GENERIC), "{message}");
    assert!(!message.contains("JSON pointer"), "{message}");
}

/// The bound of an explicit schema is 64 MiB.
#[test]
fn test_load_keeps_the_generic_text_when_referenced_files_exceed_64_mib() {
    let other = format!("{{}}{}", " ".repeat((4 << 20) - 2));
    let embedding = format!(r#"{{"$defs":{{"x":{{"$id":"{ID}","type":"object"}}}}}}"#);
    let others: Vec<String> = (0..17)
        .map(|i| format!(r#"{{"$ref":"a.json?{i}"}}"#))
        .collect();
    let root = format!(
        r#"{{"allOf":[{{"$ref":"{ID}"}},{{"$ref":"b.json"}},{}]}}"#,
        others.join(",")
    );
    let message = refusal(&[
        ("s.json", &root),
        ("a.json", &other),
        ("b.json", &embedding),
    ]);
    assert!(message.contains(GENERIC), "{message}");
    assert!(!message.contains("JSON pointer"), "{message}");
}
