#![no_main]

use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use fast_yaml_linter::{LintConfig, Linter, SchemaError, SchemaFile};
use libfuzzer_sys::fuzz_target;
use peak_alloc::PeakAlloc;

#[global_allocator]
static PEAK: PeakAlloc = PeakAlloc;

static SCHEMA_DIR: LazyLock<tempfile::TempDir> =
    LazyLock::new(|| tempfile::tempdir().expect("temporary directory for the schema"));

/// The loader bounds the compiled patterns at 512 MiB of estimated heap
/// (`MAX_COMPILED_BYTES` in `patterns.rs`).
const BOUND: usize = 512 << 20;
/// What the schema and the document themselves hold.
const SLACK: usize = BOUND / 4;
/// Patterns of the replicated schema, which doubles until the loader refuses it or it holds this
/// much heap: a schema of fuzzer size only reaches the bound by being repeated.
const STOP_AT: usize = BOUND / 16;
/// Bytes a pattern scans in the timing run.
const TEXT: usize = 256 << 10;
/// Most times a pattern may take per byte, as a multiple of the time of `^[a-z]*$` on the same
/// text; the loader refuses what takes more than a lazy DFA.
const SLOWER_THAN_REFERENCE: u32 = 200;
/// Below this a time is noise, however many times the reference it is.
const NOISE: Duration = Duration::from_millis(50);
/// Most schemas nested around the leaf of a rescanned schema.
const SHAPE_LEVELS: usize = 24;
/// Most time a file within every budget may take, sanitizers included.
const ACCEPTED_TIME: Duration = Duration::from_secs(30);

fn schema_of(count: usize, pattern: &str) -> String {
    let properties: serde_json::Map<String, serde_json::Value> = (0..count)
        .map(|i| (format!("p{i}"), serde_json::json!({"pattern": pattern})))
        .collect();
    serde_json::json!({"properties": properties}).to_string()
}

fn load(dir: &Path, schema: &str) -> Result<fast_yaml_linter::Schema, SchemaError> {
    let path = dir.join("schema.json");
    std::fs::write(&path, schema).expect("the schema file is written");
    SchemaFile::new(&path).confined_to(dir).load()
}

/// The time to lint `text` as the value of the one property of a schema that holds `pattern`.
fn lint_time(dir: &Path, pattern: &str, text: &str) -> Option<Duration> {
    let schema = load(dir, &schema_of(1, pattern)).ok()?;
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    let mut yaml = String::new();
    writeln!(yaml, "p0: {text}").ok()?;
    let started = Instant::now();
    let _ = linter.lint(&yaml);
    Some(started.elapsed())
}

/// A schema whose `unevaluated*`, `if` and `anyOf` make jsonschema validate subschemas again,
/// nested as the letters of `shape` say around a leaf that recurses.
fn rescanned_schema(shape: &str) -> String {
    let mut schema = serde_json::json!({
        "properties": {"a": {"pattern": "^[a-z]*$"}, "child": {"$ref": "#/$defs/t"}},
        "items": {"type": "integer"}
    });
    let mut definitions = serde_json::Map::new();
    for (level, letter) in shape.chars().take(SHAPE_LEVELS).enumerate() {
        schema = match letter {
            'i' => serde_json::json!({"unevaluatedItems": false, "allOf": [schema]}),
            'o' => serde_json::json!({"anyOf": [schema, {"type": "null"}]}),
            'f' => serde_json::json!({"if": {"required": ["a"]}, "then": schema}),
            'r' => {
                let name = format!("r{level}");
                definitions.insert(name.clone(), schema);
                serde_json::json!({"$ref": format!("#/$defs/{name}")})
            }
            _ => serde_json::json!({"unevaluatedProperties": {}, "allOf": [schema]}),
        };
    }
    definitions.insert("t".into(), schema);
    serde_json::json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/$defs/t",
        "$defs": definitions
    })
    .to_string()
}

/// A rescanned schema that loads is validated, or refused, in bounded time.
fn check_rescans(dir: &Path, shape: &str) {
    let Ok(schema) = load(dir, &rescanned_schema(shape)) else {
        return;
    };
    let text = "a".repeat(64 << 10);
    let mut document = format!("{{a: {text}}}");
    for _ in 0..shape.len().min(SHAPE_LEVELS) {
        document = format!("{{a: {text:.64}, child: {document}}}");
    }
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    let started = Instant::now();
    let _ = linter.lint(&document);
    let taken = started.elapsed();
    assert!(taken <= ACCEPTED_TIME, "{shape:?} took {taken:?}");
}

// A leading `~` makes the rest the shape of a rescanned schema (see `rescanned_schema`).
//
// Otherwise the input is a pattern, then a NUL byte, then the text it is matched against. The pattern is
// put in a confined schema, as a discovered config file's is, and two things that the loader's
// budgets promise are checked:
// - what the loader accepts, repeated until it refuses, never held more than its bound;
// - matching an accepted pattern takes about as long as a reference pattern does, whatever the
//   text, so that a pattern the cost model undercounts is found by the ratio, not by an absolute
//   ceiling that an input of fuzzer size cannot reach.
fuzz_target!(|input: &str| {
    if let Some(shape) = input.strip_prefix('~') {
        check_rescans(SCHEMA_DIR.path(), shape);
        return;
    }
    let (pattern, text) = input.split_once('\0').unwrap_or((input, input));
    let dir = SCHEMA_DIR.path();

    let mut count = 16;
    loop {
        PEAK.reset_peak_usage();
        let before = PEAK.current_usage();
        let loaded = load(dir, &schema_of(count, pattern));
        let peak = PEAK.peak_usage().saturating_sub(before);
        assert!(
            peak <= BOUND + SLACK,
            "{count} x {pattern:?}: {peak} bytes to load"
        );
        match loaded {
            Ok(_) if peak < STOP_AT && count < 1 << 16 => count *= 2,
            Err(SchemaError::Read { .. } | SchemaError::Outside { .. }) => panic!("{loaded:?}"),
            _ => break,
        }
    }

    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .cycle()
        .take(TEXT)
        .collect();
    if text.is_empty() {
        return;
    }
    if let Some(took) = lint_time(dir, pattern, &text) {
        let reference = lint_time(dir, "^[a-z]*$", &text).unwrap_or_default();
        assert!(
            took <= NOISE.max(reference * SLOWER_THAN_REFERENCE),
            "{pattern:?} took {took:?} on {TEXT} bytes, the reference {reference:?}"
        );
    }
});
