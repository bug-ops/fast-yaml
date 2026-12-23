//! The cost model of this module follows how one release of the validator evaluates a schema,
//! which a patch release can change.

use std::path::Path;

/// The releases that `cost`, `scans` and `ERROR_BYTES` were verified against.
const VERIFIED: [(&str, &str); 4] = [
    ("jsonschema", "0.66.1"),
    ("jsonschema-regex", "0.66.1"),
    ("jsonschema-value", "0.66.1"),
    ("referencing", "0.66.1"),
];

/// The versions of `package` that `lock`, the text of a `Cargo.lock`, holds.
fn locked_versions<'a>(lock: &'a str, package: &str) -> Vec<&'a str> {
    let name = format!("name = \"{package}\"");
    let mut lines = lock.lines();
    let mut versions = Vec::new();
    while lines.any(|line| line == name) {
        versions.extend(
            lines
                .next()
                .and_then(|line| line.strip_prefix("version = "))
                .map(|version| version.trim_matches('"')),
        );
    }
    versions
}

#[test]
fn the_locked_validator_is_the_one_the_cost_model_was_verified_on() {
    // The workspace's lock, or the package's own in a published crate
    let lock = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find_map(|dir| std::fs::read_to_string(dir.join("Cargo.lock")).ok())
        .expect("a Cargo.lock above the crate");
    for (package, verified) in VERIFIED {
        assert_eq!(
            locked_versions(&lock, package),
            [verified],
            "{package} changed: check the rules of `cost.rs`, `scans.rs` and `patterns.rs`, and \
             how `meter.rs` says a value is reached, against its source, run `tests/schema_scan_cost.rs` and \
             `tests/schema_error_memory.rs`, then update `VERIFIED` and the versions the \
             comments name"
        );
    }
}
