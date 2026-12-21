//! The bytes that the model charges for patterns against the time validation takes (#872, #877).
//!
//! A family whose time per charged byte is far above that of plain `pattern`s on strings is
//! undercounted: the model would let a file through that takes far longer than the budget implies.
#![cfg(feature = "schema")]

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fast_yaml_linter::{LintConfig, Linter, SchemaFile};
use serde_json::{Value, json};

const FEW: usize = 2;
const MANY: usize = 10;
const KEYS: usize = 4_000;
const KEY_LEN: usize = 256;
/// Allowed time per charged byte, as a multiple of the time of a string against a `pattern`.
const SLOWER_THAN_STRINGS: f64 = 5.0;

/// What a loaded machine adds to a time per byte, which hides a rate that small: only a family
/// charged orders of magnitude too little is caught.
const NOISE_NS_PER_BYTE: f64 = 100.0;

/// The best of three times `yaml` takes to lint with `schema`.
fn lint_time(dir: &Path, schema: &Value, yaml: &str) -> Duration {
    let path = dir.join("s.json");
    std::fs::write(&path, schema.to_string()).unwrap();
    let schema = SchemaFile::new(&path).confined_to(dir).load().unwrap();
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    (0..3)
        .map(|_| {
            let started = Instant::now();
            let found = linter.lint(yaml).unwrap();
            let elapsed = started.elapsed();
            assert!(found.iter().all(|d| d.code.as_str() != "schema"), "valid");
            elapsed
        })
        .min()
        .unwrap()
}

/// Nanoseconds per byte that one more pattern is charged: the same document, so that parsing and
/// the other rules cancel out.
fn rate(
    dir: &Path,
    schema: impl Fn(usize) -> Value,
    yaml: &str,
    charged_per_pattern: usize,
) -> f64 {
    let few = lint_time(dir, &schema(FEW), yaml);
    let many = lint_time(dir, &schema(MANY), yaml);
    many.saturating_sub(few).as_secs_f64() * 1e9
        / f64::from(u32::try_from((MANY - FEW) * charged_per_pattern).unwrap())
}

fn all_of(pattern: &str, count: usize) -> Value {
    json!({"allOf": vec![json!({"pattern": pattern}); count]})
}

fn keyed_document() -> String {
    let mut yaml = String::new();
    for i in 0..KEYS {
        writeln!(yaml, "x{i:0>width$}: 1", width = KEY_LEN - 1).unwrap();
    }
    yaml
}

/// Measures every family once, and says which is charged too little.
fn measure() -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let text = 1 << 20;
    let strings = format!("- {}\n- {}\n", "a".repeat(text), "b".repeat(text));
    let on_strings = rate(
        dir.path(),
        |count| json!({"items": all_of("^[a-z]*$", count)}),
        &strings,
        2 * text,
    );
    let allowed = (on_strings * SLOWER_THAN_STRINGS).max(NOISE_NS_PER_BYTE);

    let keyed = keyed_document();
    let keys = KEYS * KEY_LEN;
    // A key is also tested again by `additionalProperties`, to see whether a pattern covered it
    let matched = rate(
        dir.path(),
        |count| {
            let patterns: serde_json::Map<String, Value> = (0..count)
                .map(|i| (format!("^y{i}[a-z]*$"), json!({})))
                .collect();
            json!({"patternProperties": patterns, "additionalProperties": {}})
        },
        &keyed,
        2 * keys,
    );
    let names = rate(
        dir.path(),
        |count| json!({"propertyNames": all_of("^x[0-9]*$", count)}),
        &keyed,
        keys,
    );
    // Letters that make a search try both branches of a pattern with a large DFA, the largest the
    // loader accepts
    let letters: String = (0..text)
        .map(|i| if (i * 7 + i / 5) % 3 == 0 { 'a' } else { 'b' })
        .collect();
    // The only match is at the end, so that the whole text is searched
    let branching = format!("- {letters}abbbbbbbbbc\n- {letters}abbbbbbbbbc\n");
    let on_dfa = rate(
        dir.path(),
        |count| {
            let patterns: Vec<Value> = (0..count)
                .map(|i| json!({"pattern": format!("[ab]*a[ab]{{9}}(?:c|q{i})")}))
                .collect();
            json!({"items": {"allOf": patterns}})
        },
        &branching,
        2 * text,
    );
    // A Unicode word boundary makes the DFA quit on a byte outside ASCII, and the search then runs
    // on the NFA: charged 64 times a byte (`NFA_SEARCH_WEIGHT`). The only match is at the end.
    let short = text / 16;
    let spaced = "a b ".repeat(short / 4);
    let boundary = format!("- \u{e9}{spaced}a 0\n- \u{e9}{spaced}a 0\n");
    let on_boundary = rate(
        dir.path(),
        |count| {
            let patterns: Vec<Value> = (0..count)
                .map(|i| json!({"pattern": format!(r"\b(?:a |b ){{1,8}}0|Q{i}")}))
                .collect();
            json!({"items": {"allOf": patterns}})
        },
        &boundary,
        2 * short * 64,
    );
    if on_boundary > allowed {
        return Err(format!(
            "word boundary: {on_boundary} ns/byte, strings {on_strings}"
        ));
    }
    if on_dfa > allowed {
        return Err(format!("large DFA: {on_dfa} ns/byte, strings {on_strings}"));
    }
    if matched > allowed {
        return Err(format!(
            "patternProperties: {matched} ns/byte, strings {on_strings}"
        ));
    }
    if names > allowed {
        return Err(format!(
            "propertyNames: {names} ns/byte, strings {on_strings}"
        ));
    }
    Ok(())
}

/// A loaded machine can make one measurement slow: only a family that is too slow every time of
/// three fails.
#[test]
fn every_scan_costs_about_what_it_is_charged() {
    let mut last = Ok(());
    for _ in 0..3 {
        last = measure();
        if last.is_ok() {
            return;
        }
    }
    panic!("{}", last.unwrap_err());
}
