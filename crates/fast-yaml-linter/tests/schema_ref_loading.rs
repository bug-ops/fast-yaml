//! A valid schema loads on every run, whatever order its referenced files are retrieved in
//! (#962), and `$ref`s the validator ignores are not followed (#965).
#![cfg(feature = "schema")]

use std::fs;

use fast_yaml_linter::{Schema, SchemaError, SchemaFile};
use tempfile::TempDir;

/// The order of retrieval is new at each load.
const LOADS: usize = 40;

/// Loads `s.json` of `files` repeatedly, trusted and confined in turn.
#[track_caller]
fn assert_always_loads(files: &[(&str, &str)]) {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join("s.json");
    for load in 0..LOADS {
        let file = SchemaFile::new(&path);
        let file = if load % 2 == 0 {
            file.confined_to(dir.path())
        } else {
            file
        };
        if let Err(error) = file.load() {
            panic!("load {load}: {error}");
        }
    }
}

const TWO_POINTERS: &[(&str, &str)] = &[
    (
        "s.json",
        r#"{"allOf":[{"$ref":"api.json#/components/schemas/Pet"},{"$ref":"api.json#/components/schemas/Shop"}]}"#,
    ),
    (
        "api.json",
        r#"{"components":{"schemas":{"Pet":{"$ref":"tag.json"},"Shop":{"$ref":"address.json"}}}}"#,
    ),
    ("tag.json", r#"{"type":"object"}"#),
    ("address.json", r#"{"type":"object"}"#),
];

#[test]
fn test_load_of_two_pointers_into_one_file() {
    assert_always_loads(TWO_POINTERS);
}

#[test]
fn test_load_of_a_pointer_into_a_file_that_is_also_referenced_whole() {
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json"},{"$ref":"api.json#/components/A"}]}"#,
        ),
        ("api.json", r#"{"components":{"A":{"$ref":"t.json"}}}"#),
        ("t.json", r#"{"type":"object"}"#),
    ]);
}

#[test]
fn test_load_of_a_pointer_into_a_file_that_another_file_referred_to_first() {
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/components/A"},{"$ref":"w.json"}]}"#,
        ),
        ("w.json", r#"{"$ref":"api.json#/components/B"}"#),
        (
            "api.json",
            r#"{"components":{"A":{},"B":{"$ref":"t.json"}}}"#,
        ),
        ("t.json", r#"{"type":"object"}"#),
    ]);
}

#[test]
fn test_load_of_a_percent_encoded_pointer() {
    assert_always_loads(&[
        ("s.json", r#"{"$ref":"api.json#/components/a%20b"}"#),
        ("api.json", r#"{"components":{"a b":{"$ref":"t.json"}}}"#),
        ("t.json", r#"{"type":"object"}"#),
    ]);
}

#[test]
fn test_load_of_a_pointer_reached_through_a_local_one() {
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json"},{"$ref":"api.json#/components/A"}]}"#,
        ),
        (
            "api.json",
            r##"{"components":{"A":{"$ref":"#/components/C"},"C":{"$ref":"u.json#/x/y"}}}"##,
        ),
        ("u.json", r#"{"x":{"y":{"$ref":"v.json"}}}"#),
        ("v.json", r#"{"type":"object"}"#),
    ]);
}

#[test]
fn test_load_ignores_a_ref_in_a_then_without_if() {
    assert_always_loads(&[("s.json", r#"{"then":{"$ref":"nofile.json"}}"#)]);
    assert_always_loads(&[("s.json", r#"{"else":{"$ref":"nofile.json"}}"#)]);
}

/// The embedded id takes the second build, which has to ignore what the first one ignores.
#[test]
fn test_load_ignores_a_ref_in_a_then_without_if_after_resolving_an_embedded_id() {
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"b.json"},{"$ref":"urn:emb"}],"then":{"$ref":"nofile.json"}}"#,
        ),
        ("b.json", r#"{"$defs":{"e":{"$id":"urn:emb"}}}"#),
    ]);
}

#[test]
fn test_load_names_the_cause_and_not_a_ref_in_a_then_without_if() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("s.json");
    fs::write(
        &path,
        r#"{"allOf":[{"$ref":"urn:zzz"}],"then":{"$ref":"nofile.json"}}"#,
    )
    .unwrap();
    for _ in 0..LOADS {
        let message = Schema::load(&path).map(|_| ()).unwrap_err();
        assert!(matches!(message, SchemaError::Compile { .. }), "{message}");
        let message = message.to_string();
        assert!(message.contains("'urn:zzz'"), "{message}");
    }
}

/// A file that a schema does not read, since an `$id` declares its URI: reading it would clash
/// with the declaration, and refuse the pattern of a discovered config's schema.
const SHADOWED: &str = r#"{"pattern":"[ab]*a[ab]{20}b"}"#;
/// The id it shares a URI with.
const DECLARED: &str = r#""a":{"$id":"address.json","type":"string"}"#;
/// Embedded, so that the first build fails on the `$ref` to it.
const EMBEDDED: &str = r#"{"$defs":{"e":{"$id":"urn:emb"}}}"#;

#[test]
fn test_load_does_not_read_a_file_at_an_id_that_a_referenced_file_declares() {
    let bundle =
        format!(r#"{{"$defs":{{{DECLARED},"e":{{"$id":"urn:emb"}}}},"$ref":"address.json"}}"#);
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"bundle.json"},{"$ref":"urn:emb"}]}"#,
        ),
        ("bundle.json", &bundle),
        ("address.json", SHADOWED),
    ]);
}

#[test]
fn test_load_does_not_read_a_file_at_an_id_that_the_root_declares() {
    for declaring in [
        format!(r#""$defs":{{{DECLARED}}}"#),
        format!(r#""then":{{"$defs":{{{DECLARED}}}}}"#),
    ] {
        let root = format!(
            r#"{{{declaring},"allOf":[{{"$ref":"address.json"}},{{"$ref":"b.json"}},{{"$ref":"urn:emb"}}]}}"#
        );
        assert_always_loads(&[
            ("s.json", &root),
            ("b.json", EMBEDDED),
            ("address.json", SHADOWED),
        ]);
    }
}

/// The resolver crawls what the pointer it retrieves a file for leads to, and knows the ids there.
#[test]
fn test_load_does_not_compare_a_file_at_an_id_that_a_pointer_declares() {
    let dir = TempDir::new().unwrap();
    for (name, text) in [
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/components/X"},{"$ref":"t.json"},{"$ref":"urn:emb"}]}"#,
        ),
        (
            "api.json",
            r#"{"components":{"X":{"$id":"emb.json","type":"string"}},"$defs":{"e":{"$id":"urn:emb"}}}"#,
        ),
        ("t.json", r#"{"$ref":"u.json"}"#),
        ("u.json", r#"{"$ref":"emb.json"}"#),
        ("emb.json", r#"{"type":"object"}"#),
    ] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    for load in 0..LOADS {
        if let Err(error) = Schema::load(&dir.path().join("s.json")) {
            panic!("load {load}: {error}");
        }
    }
}

/// Loads `s.json` of `files` repeatedly, trusted and confined in turn, each load refused for
/// `emb.json` standing for two schemas.
#[track_caller]
fn assert_always_clashes(files: &[(&str, &str)]) {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join("s.json");
    for load in 0..LOADS {
        let file = SchemaFile::new(&path);
        let file = if load % 2 == 0 {
            file.confined_to(dir.path())
        } else {
            file
        };
        match file.load() {
            Err(error @ SchemaError::Compile { .. }) => {
                let message = error.to_string();
                assert!(
                    message.contains("emb.json' is declared by both"),
                    "{message}"
                );
            }
            other => panic!("load {load}: {:?}", other.map(|_| "loaded")),
        }
    }
}

/// A pointer the resolver does not crawl declares nothing it knows, so it reads the file at the
/// URI of the id there, which then stands for two schemas.
#[test]
fn test_load_compares_a_file_at_an_id_behind_a_percent_encoded_pointer() {
    assert_always_clashes(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/components/a%20b"},{"$ref":"t.json"}]}"#,
        ),
        (
            "api.json",
            r#"{"components":{"a b":{"$id":"emb.json","title":"EMBEDDED"}}}"#,
        ),
        ("t.json", r#"{"$ref":"u.json"}"#),
        (
            "u.json",
            r#"{"allOf":[{"$ref":"emb.json"},{"$ref":"late.json"},{"$ref":"urn:late"}]}"#,
        ),
        ("emb.json", r#"{"type":"number"}"#),
        ("late.json", r#"{"$defs":{"e":{"$id":"urn:late"}}}"#),
    ]);
    assert_always_clashes(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/components/a%20b"},{"$ref":"t.json"},{"$ref":"urn:emb"}]}"#,
        ),
        (
            "api.json",
            r#"{"components":{"a b":{"$id":"emb.json","title":"EMBEDDED"}},"$defs":{"e":{"$id":"urn:emb"}}}"#,
        ),
        ("t.json", r#"{"$ref":"u.json"}"#),
        ("u.json", r#"{"$ref":"emb.json"}"#),
        ("emb.json", r#"{"type":"number"}"#),
    ]);
}

/// The resolver crawls only the pointers that named a file before it asked for it, not one in a
/// file it asked for along with it.
#[test]
fn test_load_compares_a_file_at_an_id_behind_a_pointer_of_a_file_read_along_with_it() {
    assert_always_clashes(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"a.json"},{"$ref":"b.json"},{"$ref":"t.json"},{"$ref":"urn:emb"}]}"#,
        ),
        ("a.json", r#"{"$ref":"b.json#/components/X"}"#),
        (
            "b.json",
            r#"{"components":{"X":{"$id":"emb.json","title":"EMBEDDED"}},"$defs":{"e":{"$id":"urn:emb"}}}"#,
        ),
        ("t.json", r#"{"$ref":"u.json"}"#),
        ("u.json", r#"{"$ref":"emb.json"}"#),
        ("emb.json", r#"{"type":"number"}"#),
    ]);
}

/// The resolver crawls the pointer of one of the references that name a file at once, whichever
/// comes first: the file at the URI of an id behind the other is read and clashes with it.
#[test]
fn test_load_compares_a_file_at_an_id_behind_one_of_two_pointers_into_a_file() {
    let x = "api.json#/components/X";
    let y = "api.json#/components/Y";
    for [first, second] in [[x, y], [y, x], [x, "api.json"], ["api.json", x]] {
        // The resolver does not decode the pointer into `p.json`, so the first build fails
        let root = format!(
            r#"{{"allOf":[{{"$ref":"{first}"}},{{"$ref":"{second}"}},{{"$ref":"p.json#/components/a%20b"}},{{"$ref":"t.json"}}]}}"#
        );
        assert_always_clashes(&[
            ("s.json", &root),
            (
                "api.json",
                r#"{"components":{"X":{"$id":"emb.json","title":"EMBEDDED"},"Y":{}}}"#,
            ),
            ("p.json", r#"{"components":{"a b":{"$ref":"late.json"}}}"#),
            ("late.json", r#"{"type":"object"}"#),
            ("t.json", r#"{"$ref":"u.json"}"#),
            ("u.json", r#"{"$ref":"emb.json"}"#),
            ("emb.json", r#"{"type":"number"}"#),
        ]);
    }
}

/// A `$id` below `$defs` of the root can take over the base of a local pointer: here the one into
/// `components` of the root, which the resolver resolves relative to `other.json`.
#[test]
fn test_load_of_a_local_pointer_under_an_id_of_the_root() {
    assert_always_loads(&[
        (
            "s.json",
            r##"{"$ref":"#/$defs/n","$defs":{"n":{"$id":"other.json","$ref":"#/components/X","components":{"X":{"type":"object"}}}},"components":{"X":{"$ref":"a.json"}}}"##,
        ),
        (
            "a.json",
            r#"{"allOf":[{"$ref":"b.json"},{"$ref":"urn:p"}]}"#,
        ),
        (
            "b.json",
            r#"{"$defs":{"m":{"$id":"urn:p","type":"object"}}}"#,
        ),
    ]);
}

/// The id is behind a pointer into a file that is referenced again, through another file, by a
/// second pointer: the file at its URI is read and clashes with it.
#[test]
fn test_load_compares_a_file_at_an_id_behind_a_pointer_into_a_file_referred_to_twice() {
    assert_always_clashes(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/components/a%20b"},{"$ref":"t.json"}]}"#,
        ),
        (
            "api.json",
            r#"{"components":{"a b":{"$ref":"f.json#/components/X"}}}"#,
        ),
        (
            "f.json",
            r#"{"components":{"X":{"$id":"emb.json","title":"EMBEDDED"},"Y":{}},"$ref":"w.json"}"#,
        ),
        ("t.json", r#"{"$ref":"u.json"}"#),
        ("u.json", r#"{"$ref":"f.json#/components/Y"}"#),
        (
            "w.json",
            r#"{"allOf":[{"$ref":"emb.json"},{"$ref":"late.json"},{"$ref":"urn:late"}]}"#,
        ),
        ("emb.json", r#"{"type":"number"}"#),
        ("late.json", r#"{"$defs":{"e":{"$id":"urn:late"}}}"#),
    ]);
}

/// The file that only an ignored `else` refers to declares the id that the root refers to.
#[test]
fn test_load_resolves_an_id_of_a_file_that_only_an_ignored_else_reaches() {
    assert_always_loads(&[
        (
            "s.json",
            r#"{"allOf":[{"$ref":"urn:p"}],"else":{"$ref":"a.json"}}"#,
        ),
        ("a.json", r#"{"$defs":{"m":{"$id":"urn:p"}}}"#),
    ]);
}

/// Found by fuzzing against a loader that read every file named: it refused each for a clash or
/// a file that the schema does not need.
const FUZZED: [&[(&str, &str)]; 5] = [
    &[
        (
            "s.json",
            r##"{"allOf": [{"$ref": "urn:q"}], "$defs": {"m": {"$id": "urn:p", "$ref": "#/components/X", "$defs": {"i": {"$ref": "urn:q"}}}, "n": {"$id": "emb.json"}}, "components": {"X": {"$id": "a.json", "$ref": "b.json"}, "Y": {"$ref": "c.json", "type": "string"}}, "else": {}}"##,
        ),
        ("a.json", r#"{"$id": "b.json"}"#),
        (
            "b.json",
            r#"{"$id": "b.json", "$defs": {"m": {"$defs": {"i": {"$id": "d.json"}}}, "n": {"$id": "urn:q"}}, "components": {"X": {"$ref": "d.json", "$defs": {"i": {"$ref": "b.json"}}}, "Y": {"$ref": "a.json#/components/Y"}}}"#,
        ),
        (
            "c.json",
            r#"{"components": {"X": {}, "Y": {"$defs": {"i": {"type": "string"}}}}}"#,
        ),
        (
            "d.json",
            r#"{"allOf": [{"$ref": "b.json#/components/Y"}, {"$ref": "urn:p"}], "$defs": {"m": {}}, "components": {"X": {"$ref": "d.json", "$defs": {"i": {}}}, "Y": {"$ref": "emb.json"}}}"#,
        ),
    ],
    &[
        (
            "s.json",
            r##"{"allOf": [{"$ref": "b.json#/components/Y"}, {"$ref": "urn:q"}, {"$ref": "a.json#/components/%58"}], "$defs": {"m": {"$ref": "#/components/Y"}}, "components": {"X": {}, "Y": {"$id": "emb.json", "$ref": "d.json"}}}"##,
        ),
        (
            "a.json",
            r#"{"$defs": {"m": {"$id": "urn:q"}}, "components": {"X": {}, "Y": {}}}"#,
        ),
        (
            "b.json",
            r#"{"allOf": [{"$ref": "b.json#/components/X"}, {"$ref": "b.json"}], "components": {"X": {"$ref": "emb.json", "$defs": {"i": {}}}, "Y": {}}}"#,
        ),
        (
            "c.json",
            r#"{"allOf": [{"$ref": "a.json"}], "$defs": {"m": {"$id": "urn:p", "$ref": "b.json"}, "n": {"$defs": {"i": {"$ref": "a.json#/components/Y"}}}}, "components": {"X": {"$ref": "b.json#/components/X"}, "Y": {"$anchor": "anc"}}}"#,
        ),
        (
            "d.json",
            r#"{"allOf": [{"$ref": "b.json"}, {"$ref": "d.json"}], "$defs": {"m": {"$defs": {"i": {}}}}, "components": {"X": {"$ref": "d.json#/components/Y"}, "Y": {"$ref": "d.json#anc"}}}"#,
        ),
        ("emb.json", r#"{"type": "object"}"#),
    ],
    &[
        (
            "s.json",
            r#"{"allOf": [{"$ref": "emb.json"}], "$defs": {"m": {"$ref": "b.json", "$defs": {"i": {"$ref": "b.json"}}}, "n": {"$anchor": "anc"}}, "components": {"X": {"$ref": "urn:p"}, "Y": {"$ref": "emb.json"}}}"#,
        ),
        (
            "a.json",
            r#"{"allOf": [{"$ref": "b.json"}], "$defs": {"m": {"$id": "emb.json", "$defs": {"i": {"$id": "c.json", "$ref": "b.json", "$anchor": "anc"}}}, "n": {"$id": "d.json", "$ref": "b.json"}}, "components": {"X": {"$id": "urn:p", "$ref": "b.json"}, "Y": {"$id": "b.json", "$ref": "a.json"}}}"#,
        ),
        (
            "b.json",
            r##"{"$defs": {"m": {}}, "components": {"X": {"$ref": "#/components/X"}, "Y": {"$ref": "d.json#/components/Y"}}, "then": {"$ref": "a.json"}, "$schema": "http://json-schema.org/draft-07/schema#"}"##,
        ),
        (
            "c.json",
            r#"{"$defs": {"m": {}, "n": {}}, "components": {"X": {}, "Y": {}}}"#,
        ),
        (
            "d.json",
            r#"{"allOf": [{"$ref": "urn:q"}], "components": {"X": {}, "Y": {"$id": "urn:q", "$ref": "c.json#/components/Y", "$defs": {"i": {"$ref": "a.json"}}}}}"#,
        ),
    ],
    &[
        (
            "s.json",
            r#"{"allOf": [{"$ref": "urn:q"}, {"$ref": "a.json"}], "components": {"X": {}, "Y": {}}, "$schema": "https://json-schema.org/draft/2019-09/schema"}"#,
        ),
        (
            "a.json",
            r#"{"$defs": {"m": {"$id": "urn:q"}, "n": {"$ref": "d.json"}}, "components": {"X": {}, "Y": {"$ref": "urn:q"}}, "then": {"$ref": "c.json#/components/%58"}}"#,
        ),
        (
            "b.json",
            r#"{"allOf": [{"$ref": "d.json#/components/%58"}, {"$ref": "c.json"}], "$defs": {"m": {"$defs": {"i": {}}}, "n": {"$id": "a.json"}}, "components": {"X": {"$defs": {"i": {"$ref": "urn:q"}}}, "Y": {"$id": "urn:p", "$ref": "urn:q"}}}"#,
        ),
        (
            "c.json",
            r#"{"allOf": [{"$ref": "d.json"}, {"$ref": "c.json"}], "components": {"X": {"$id": "emb.json"}, "Y": {"$id": "c.json", "type": "string"}}}"#,
        ),
        (
            "d.json",
            r#"{"allOf": [{"$ref": "emb.json"}, {"$ref": "c.json"}], "$defs": {"m": {"$ref": "c.json"}}, "components": {"X": {"$ref": "d.json", "$anchor": "anc"}, "Y": {"$defs": {"i": {}}}}}"#,
        ),
        ("emb.json", r#"{"type": "object"}"#),
    ],
    &[
        (
            "s.json",
            r##"{"allOf": [{"$ref": "#/components/Y"}], "$defs": {"m": {"$ref": "b.json"}}, "components": {"X": {"$id": "emb.json"}, "Y": {"$id": "urn:q", "$ref": "a.json"}, "a b": {"$ref": "b.json", "$anchor": "anc"}}}"##,
        ),
        (
            "a.json",
            r#"{"components": {"X": {"$id": "a.json"}, "Y": {"$id": "urn:p", "type": "string"}, "a b": {"$ref": "urn:p"}}}"#,
        ),
        (
            "b.json",
            r##"{"$defs": {"m": {"$ref": "#/components/X"}}, "components": {"X": {"$ref": "c.json", "$anchor": "anc"}, "Y": {"type": "string"}, "a b": {}}, "else": {"$ref": "a.json#/components/a%20b", "$defs": {"i": {"$anchor": "anc"}}}}"##,
        ),
        (
            "c.json",
            r#"{"allOf": [{"$ref": "c.json"}], "components": {"X": {"type": "string", "$defs": {"i": {"$ref": "c.json", "$anchor": "anc"}}}, "Y": {"$defs": {"i": {}}}, "a b": {}}}"#,
        ),
        (
            "d.json",
            r#"{"components": {"X": {"$defs": {"i": {"$ref": "emb.json"}}}, "Y": {"type": "string", "$defs": {"i": {}}}, "a b": {"$ref": "d.json", "type": "string"}}, "then": {}}"#,
        ),
        ("emb.json", r#"{"type": "object"}"#),
    ],
];

#[test]
fn test_load_of_schemas_that_reading_every_named_file_refused() {
    for files in FUZZED {
        assert_always_loads(files);
    }
}

/// Over 4 MiB of referenced files the files found missing are not registered, so none of them is
/// one that declares an id where only a JSON pointer leads.
#[test]
fn test_load_over_the_cap_names_a_file_behind_a_second_pointer_as_missing() {
    let padding = format!(r#"{{"description":"{}"}}"#, "x".repeat(5 << 19));
    let dir = TempDir::new().unwrap();
    for (name, text) in [
        (
            "s.json",
            r#"{"allOf":[{"$ref":"api.json#/x/A"},{"$ref":"api.json#/x/B"},{"$ref":"api.json#/x/C"}]}"#,
        ),
        (
            "api.json",
            r#"{"x":{"A":{"$ref":"p1.json"},"B":{"$ref":"c.json"},"C":{"$ref":"p2.json"}}}"#,
        ),
        ("c.json", r#"{"type":"string"}"#),
        ("p1.json", &padding),
        ("p2.json", &padding),
    ] {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join("s.json");
    for load in 0..LOADS {
        let file = SchemaFile::new(&path);
        let file = if load % 2 == 0 {
            file.confined_to(dir.path())
        } else {
            file
        };
        // Which files the builds read, and so whether it loads, is random above the cap
        if let Err(error) = file.load() {
            let message = error.to_string();
            assert!(message.contains("is not present"), "{message}");
        }
    }
}

/// Each file of a chain is behind a percent-encoded pointer, which the crawl of `referencing`
/// passes over, so finding each takes a round of its own.
#[test]
fn test_load_reads_passed_over_files_up_to_the_round_limit() {
    const ROUNDS: usize = 16;
    for passed_over in [ROUNDS, ROUNDS + 1] {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("s.json");
        let link = |next: usize| format!(r#"{{"$ref":"f{next}.json#/x%20y"}}"#);
        fs::write(&path, link(0)).unwrap();
        for file in 0..=passed_over {
            let schema = if file == passed_over {
                r#"{"type":"object"}"#.to_owned()
            } else {
                link(file + 1)
            };
            let text = format!(r#"{{"x y":{schema}}}"#);
            fs::write(dir.path().join(format!("f{file}.json")), text).unwrap();
        }
        for load in 0..2 {
            let file = SchemaFile::new(&path);
            let file = if load == 0 {
                file.confined_to(dir.path())
            } else {
                file
            };
            match file.load() {
                Ok(_) => assert_eq!(passed_over, ROUNDS),
                Err(error) => {
                    let message = error.to_string();
                    assert_eq!(passed_over, ROUNDS + 1, "{message}");
                    assert!(message.contains("is not present"), "{message}");
                }
            }
        }
    }
}
