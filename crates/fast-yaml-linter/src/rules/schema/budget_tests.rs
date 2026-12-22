//! The estimate that bounds the patterns of a confined schema (#873, #877) against the heap the
//! schema really holds, to compile and to match: a schema that is accepted must not need more
//! than the bound, so a family of patterns that the estimate undercounts fails here.
//!
//! The bound is scaled down to [`LIMIT`] so that the tests stay fast; the estimate is linear in
//! the number of patterns. The allocator counts the whole process: the tests are meant for
//! `cargo nextest`, which runs each in its own.

use std::assert_matches;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use peak_alloc::PeakAlloc;

use super::patterns::PatternBudget;
use super::{Schema, SchemaError};
use crate::{LintConfig, Linter};

#[global_allocator]
static PEAK: PeakAlloc = PeakAlloc;

/// The bound the tests load with, in estimated bytes.
const LIMIT: usize = 32 << 20;
/// The text and node of the schema and the document, held while they are used.
const SLACK: usize = LIMIT / 4;
/// Most patterns matched, which keeps the document small.
const MATCHED: usize = 512;
const TEXT: usize = 20_000;

fn schema_of(count: usize, source: &dyn Fn(usize) -> String) -> String {
    let properties: serde_json::Map<String, serde_json::Value> = (0..count)
        .map(|i| (format!("p{i}"), serde_json::json!({"pattern": source(i)})))
        .collect();
    serde_json::json!({"properties": properties}).to_string()
}

/// Heap growth at the peak of `run`.
fn peak_of<T>(run: impl FnOnce() -> T) -> (T, usize) {
    PEAK.reset_peak_usage();
    let before = PEAK.current_usage();
    let result = run();
    (result, PEAK.peak_usage().saturating_sub(before))
}

fn load(dir: &Path, schema: &str) -> Result<Schema, SchemaError> {
    let path = dir.join("s.json");
    std::fs::write(&path, schema).unwrap();
    Schema::load_with(&path, Some(dir), PatternBudget::with_limit(LIMIT))
}

/// A document that gives the first properties a string of the two letters that make a search try
/// both branches of a pattern.
fn document(count: usize) -> String {
    let text: String = (0..TEXT)
        .map(|i| if (i * 7 + i / 5) % 3 == 0 { 'a' } else { 'b' })
        .collect();
    let mut yaml = String::new();
    for i in 0..count.min(MATCHED) {
        writeln!(yaml, "p{i}: {text}").unwrap();
    }
    yaml
}

/// A document that gives each of the first properties a string its own pattern `^[a-z]{n}<hex>$`
/// matches, so that every search runs to its end.
fn matching_document(count: usize, n: usize) -> String {
    let mut yaml = String::new();
    for i in 0..count.min(MATCHED) {
        writeln!(yaml, "p{i}: {}{i:x}", "a".repeat(n)).unwrap();
    }
    yaml
}

/// Peak heap of linting the document of `count` properties against `schema`.
fn match_peak(schema: Schema, count: usize, document: impl Fn(usize) -> String) -> usize {
    let yaml = document(count);
    let linter = Linter::with_config(LintConfig::new().with_schema(Arc::new(schema)));
    let (found, peak) = peak_of(|| linter.lint(&yaml).unwrap());
    drop(found);
    peak
}

/// Doubles the patterns of `source` until the load is refused, and checks every load before it,
/// and the matching of the last one.
fn assert_accepted_within_the_bound(
    name: &str,
    source: &dyn Fn(usize) -> String,
    document: &dyn Fn(usize) -> String,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut accepted = None;
    let mut count = 32;
    loop {
        let schema = schema_of(count, source);
        let (loaded, load_peak) = peak_of(|| load(dir.path(), &schema));
        match loaded {
            Ok(_) => {
                assert!(
                    load_peak <= LIMIT + SLACK,
                    "{name} x {count}: {load_peak} to load"
                );
                accepted = Some((count, schema));
            }
            Err(SchemaError::Costly { .. }) => break,
            Err(SchemaError::Compile { .. }) => return,
            Err(other) => panic!("{other}"),
        }
        if count > 1 << 20 {
            break;
        }
        count *= 2;
    }
    let (count, schema) =
        accepted.unwrap_or_else(|| panic!("{name}: even 32 patterns are refused"));
    let run = match_peak(load(dir.path(), &schema).unwrap(), count, document);
    assert!(
        run <= LIMIT + SLACK,
        "{name} x {count}: {run} bytes to match"
    );
}

macro_rules! accepted_within_the_bound {
    ($($name:ident: $source:expr;)*) => {$(
        #[test]
        fn $name() {
            assert_accepted_within_the_bound(stringify!($name), &$source, &document);
        }
    )*};
}

#[test]
fn range_1000_matched() {
    assert_accepted_within_the_bound(
        "range_1000_matched",
        &|i| format!("^[a-z]{{1000}}{i:x}$"),
        &|count| matching_document(count, 1000),
    );
}

#[test]
fn range_3000_matched() {
    assert_accepted_within_the_bound(
        "range_3000_matched",
        &|i| format!("^[a-z]{{3000}}{i:x}$"),
        &|count| matching_document(count, 3000),
    );
}

accepted_within_the_bound! {
    range: |i| format!("^[a-z]{{3000}}{i:x}$");
    negated: |i| format!("^[^a]{{200}}{i:x}$");
    nested: |i| format!("^(a{{10}}){{100}}{i:x}$");
    property: |i| format!(r"^\p{{L}}+-{i:x}$");
    folded: |i| format!("(?i)abc{{200}}{i:x}");
    ecma_class: |i| format!("[[][a-z]{{200}}{i:x}");
    unanchored: |i| format!("a.*b{i}$");
    large_dfa: |i| format!("[ab]*a[ab]{{8}}c{i:x}");
    large_anchored_dfa: |i| format!("^[ab]*a[ab]{{10}}c{i:x}$");
}

/// Outside ASCII the search of a word boundary runs on the NFA, whose caches grow with it.
#[test]
fn word_boundary_searched_on_the_nfa() {
    assert_accepted_within_the_bound(
        "word_boundary_searched_on_the_nfa",
        &|i| format!(r"^[\p{{L}}]+\b-{i:x}$"),
        &|count| {
            let text = "é".repeat(TEXT / 2);
            let mut yaml = String::new();
            for i in 0..count.min(MATCHED) {
                writeln!(yaml, "p{i}: {text}-{i:x}").unwrap();
            }
            yaml
        },
    );
}

#[test]
fn a_refusal_costs_little_memory() {
    let dir = tempfile::tempdir().unwrap();
    let families: [&dyn Fn(usize) -> String; 5] = [
        &|i| format!(r"[ab]*a[ab]{{20}}c\b|q{i:x}"),
        &|i| format!(r"\B[ab]*a[ab]{{20}}c{i:x}"),
        &|i| format!("^[a-z]{{3000}}{i:x}$"),
        &|i| format!("[[][a-z]{{3000}}{i:x}"),
        &|i| format!("[ab]*a[ab]{{20}}c{i:x}"),
    ];
    for source in families {
        let schema = schema_of(20_000, source);
        let (loaded, peak) = peak_of(|| load(dir.path(), &schema));
        assert_matches!(loaded, Err(SchemaError::Costly { .. }));
        assert!(peak < LIMIT / 2, "{peak} bytes to refuse");
    }
}
