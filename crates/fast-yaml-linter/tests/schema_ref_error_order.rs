//! A schema with several failing `$ref`s is refused for the same one on every load (#959).
#![cfg(feature = "schema")]

use std::fs;

use fast_yaml_linter::{Schema, SchemaFile};
use tempfile::TempDir;

/// The order of retrieval is new at each load, so this many loads of two failing references agree
/// by chance once in 2^39.
const LOADS: usize = 40;

/// The one message that every load of `files`, the root being `s.json`, fails with.
#[track_caller]
fn refusal(files: &[(&str, &str)]) -> String {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join("s.json");
    let message = |confined: bool| {
        let file = SchemaFile::new(&path);
        let file = if confined {
            file.confined_to(dir.path())
        } else {
            file
        };
        file.load().map(|_| ()).unwrap_err().to_string()
    };
    let first = message(false);
    for load in 1..LOADS {
        assert_eq!(message(load % 2 == 0), first);
    }
    first
}

#[track_caller]
fn assert_names(files: &[(&str, &str)], named: &str) {
    let message = refusal(files);
    assert!(message.contains("invalid schema"), "{message}");
    assert!(message.contains(named), "no {named:?} in: {message}");
}

#[test]
fn test_load_names_the_first_of_two_references_that_fail_differently() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"b.json"},{"$ref":"urn:nothing:here"},{"$ref":"nofile.json"}]}"#,
            ),
            ("b.json", r#"{"type":"object"}"#),
        ],
        "nofile.json' is not present",
    );
}

#[test]
fn test_load_names_the_first_of_several_missing_files() {
    assert_names(
        &[(
            "s.json",
            r#"{"allOf":[{"$ref":"z.json"},{"$ref":"m.json"},{"$ref":"a.json"},{"$ref":"q.json"}]}"#,
        )],
        "a.json' is not present",
    );
}

#[test]
fn test_load_names_a_reference_of_a_referenced_file_that_sorts_first() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"m.json"},{"$ref":"z.json"}]}"#,
            ),
            ("m.json", r#"{"$ref":"n.json"}"#),
            ("n.json", r#"{"$ref":"a.json"}"#),
        ],
        "a.json' is not present",
    );
}

#[test]
fn test_load_names_a_referenced_file_that_is_not_json() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"c.json"},{"$ref":"b.json"}]}"#,
            ),
            ("b.json", "{"),
            ("c.json", "["),
        ],
        "b.json' is not present",
    );
}

#[test]
fn test_load_does_not_name_a_schema_dialect_that_is_ignored() {
    assert_names(
        &[(
            "s.json",
            r#"{"properties":{"p":{"$schema":"urn:aaa"}},"allOf":[{"$ref":"urn:zzz"},{"$ref":"urn:yyy"}]}"#,
        )],
        "'urn:yyy' is not present",
    );
}

#[test]
fn test_load_names_the_first_of_the_malformed_references_of_two_files() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"c.json"},{"$ref":"b.json"}]}"#,
            ),
            ("b.json", r#"{"$ref":"http://[b"}"#),
            ("c.json", r#"{"$ref":"http://[c"}"#),
        ],
        "http://[b",
    );
}

#[test]
fn test_load_names_the_same_malformed_reference_beside_a_missing_one() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"c.json"},{"$ref":"b.json"},{"$ref":"urn:nothing:here"}]}"#,
            ),
            ("b.json", r#"{"$ref":"http://[b"}"#),
            ("c.json", r#"{"$ref":"http://[c"}"#),
        ],
        "http://[b",
    );
}

/// `referencing` reads what a pointer leads to in another file for one pointer of it only, the one
/// it happens to retrieve the file for.
#[test]
fn test_load_names_the_first_malformed_reference_that_pointers_lead_to() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"shops.json#/components/Shop"},{"$ref":"pets.json#/components/Pet"}]}"#,
            ),
            (
                "pets.json",
                r#"{"components":{"Pet":{"$ref":"pet tag.json"}}}"#,
            ),
            (
                "shops.json",
                r#"{"components":{"Shop":{"$ref":"shop address.json"}}}"#,
            ),
        ],
        "'pet tag.json'",
    );
}

#[test]
fn test_load_names_a_malformed_reference_behind_a_pointer_before_a_later_file() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"b.json#/components/x"},{"$ref":"c.json"}]}"#,
            ),
            ("b.json", r#"{"components":{"x":{"$ref":"b b.json"}}}"#),
            ("c.json", r#"{"$ref":"c c.json"}"#),
        ],
        "'b b.json'",
    );
}

#[test]
fn test_load_names_the_first_of_the_malformed_dialects_and_ids_of_two_files() {
    let files = [
        (
            "s.json",
            r#"{"allOf":[{"$ref":"c.json"},{"$ref":"b.json"}]}"#,
        ),
        ("b.json", r#"{"$schema":"b b"}"#),
        ("c.json", r#"{"$schema":"c c"}"#),
    ];
    assert_names(&files, "'b b'");
    assert_names(
        &[
            files[0],
            ("b.json", r#"{"$id":"b b"}"#),
            ("c.json", r#"{"$id":"c c"}"#),
        ],
        "'b b'",
    );
}

/// Only the bundled drafts are not resolved, not every dialect on their host.
#[test]
fn test_load_names_the_first_malformed_dialect_on_the_host_of_the_bundled_drafts() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"c.json"},{"$ref":"b.json"}]}"#,
            ),
            ("b.json", r#"{"$schema":"https://json-schema.org/bad b"}"#),
            ("c.json", r#"{"$schema":"https://json-schema.org/bad c"}"#),
        ],
        "bad b'",
    );
}

#[test]
fn test_load_names_the_first_missing_reference_after_resolving_an_embedded_id() {
    assert_names(
        &[
            (
                "s.json",
                r#"{"allOf":[{"$ref":"b.json"},{"$ref":"urn:emb"},{"$ref":"urn:zz"},{"$ref":"urn:aa"}]}"#,
            ),
            ("b.json", r#"{"$defs":{"e":{"$id":"urn:emb"}}}"#),
        ],
        "'urn:aa' is not present",
    );
}

/// Above 4 MiB of referenced files the first is not sought, as that reads all of them again, so
/// either reference is named. Both showing up is what tells that no such reading happens.
#[test]
fn test_load_does_not_order_the_failures_of_a_schema_over_the_cap_on_reading() {
    let dir = TempDir::new().unwrap();
    let big = format!(r#"{{"description":"{}"}}"#, "x".repeat(5 << 19));
    for name in ["big1.json", "big2.json"] {
        fs::write(dir.path().join(name), &big).unwrap();
    }
    let path = dir.path().join("s.json");
    let root = r#"{"allOf":[{"$ref":"big1.json"},{"$ref":"big2.json"},{"$ref":"a.json"},{"$ref":"z.json"}]}"#;
    fs::write(&path, root).unwrap();

    let mut named = [false; 2];
    for _ in 0..LOADS {
        let message = Schema::load(&path).unwrap_err().to_string();
        let found = ["a.json' is not present", "z.json' is not present"]
            .map(|missing| message.contains(missing));
        assert!(
            message.contains("invalid schema") && found != [false; 2],
            "{message}"
        );
        named = [named[0] || found[0], named[1] || found[1]];
        if named == [true; 2] {
            return;
        }
    }
    panic!("one reference was named by all of {LOADS} loads: {named:?}");
}

#[test]
fn test_load_of_a_single_failing_reference_keeps_its_message() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("s.json");
    fs::write(&path, r#"{"$ref":"urn:nothing:here"}"#).unwrap();
    let message = Schema::load(&path).unwrap_err().to_string();
    assert!(
        message.ends_with(
            "Resource 'urn:nothing:here' is not present in a registry and retrieving it failed: \
             refused: only files inside the schema directory, not 'urn:nothing:here'"
        ),
        "{message}"
    );
}
