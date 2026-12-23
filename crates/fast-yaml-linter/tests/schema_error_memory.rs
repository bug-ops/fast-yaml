//! The memory of one kept validation error against what the schema budget charges for it (#921).
//!
//! A test binary of its own: the allocator counts the whole process.
#![cfg(feature = "schema")]

use jsonschema::ValidationError;
use jsonschema::error::ValidationErrorKind;
use peak_alloc::PeakAlloc;
use serde_json::{Value, json};

#[path = "../src/rules/schema/error_bytes.rs"]
mod error_bytes;

#[global_allocator]
static PEAK: PeakAlloc = PeakAlloc;

/// Errors of one case, enough that what is allocated once does not count.
const VALUES: usize = 16_385;

/// An error and those it holds.
fn kept(error: &ValidationError<'_>) -> usize {
    1 + match error.kind() {
        ValidationErrorKind::AnyOf { context }
        | ValidationErrorKind::OneOfMultipleValid { context }
        | ValidationErrorKind::OneOfNotValid { context } => {
            context.iter().flatten().map(kept).sum()
        }
        ValidationErrorKind::PropertyNames { error } => kept(error),
        _ => 0,
    }
}

/// Peak heap per kept error of listing what `instance` breaks of `schema`.
fn bytes_per_error(schema: &Value, instance: &Value) -> usize {
    // A base URI, as the loader sets one, which each error then locates its keyword under
    let validator = jsonschema::options()
        .with_base_uri("file:///a/project/directory/of/some/depth/schema.json")
        .build(schema)
        .unwrap();
    // What the validator allocates on first use is not counted
    drop(validator.iter_errors(instance).collect::<Vec<_>>());
    PEAK.reset_peak_usage();
    let before = PEAK.current_usage();
    let errors: Vec<_> = validator.iter_errors(instance).collect();
    let peak = PEAK.peak_usage().saturating_sub(before);
    let count: usize = errors.iter().map(kept).sum();
    assert!(count >= VALUES, "{schema}: {count} errors");
    peak / count
}

/// One test, so that no other one allocates while it measures.
#[test]
fn a_kept_error_takes_no_more_than_it_is_charged() {
    let of = |value: Value| Value::Array(vec![value; VALUES]);
    let chain = json!({
        "items": {"$ref": "#/$defs/a"},
        "$defs": {
            "a": {"$ref": "#/$defs/b"},
            "b": {"$ref": "#/$defs/c"},
            "c": {"$ref": "#/$defs/d"},
            "d": {"$ref": "#/$defs/e"},
            "e": {"$ref": "#/$defs/f"},
            "f": {"$ref": "#/$defs/g"},
            "g": {"$ref": "#/$defs/h"},
            "h": {"type": "string"}
        }
    });
    let cases = [
        (json!({"items": {"type": "string"}}), of(json!(1))),
        (chain, of(json!(1))),
        (
            json!({"items": {"anyOf": [{"type": "string"}, {"type": "null"}]}}),
            of(json!(1)),
        ),
        (
            json!({"items": {"oneOf": [{"type": "string"}]}}),
            of(json!(1)),
        ),
        (
            json!({"items": {"unevaluatedItems": false}}),
            of(json!([1])),
        ),
        (
            json!({"items": {"additionalProperties": false}}),
            of(json!({"k": 1})),
        ),
        (
            json!({"propertyNames": {"type": "integer"}}),
            Value::Object((0..VALUES).map(|i| (i.to_string(), json!(1))).collect()),
        ),
    ];
    for (schema, instance) in cases {
        let taken = bytes_per_error(&schema, &instance);
        assert!(
            taken <= error_bytes::ERROR_BYTES,
            "{schema}: {taken} bytes per error"
        );
    }
}
