//! YAML serialization functions for Node.js.
//!
//! This module provides safe YAML serialization functions that convert
//! JavaScript objects to YAML strings.

use crate::conversion::{JsDumper, js_to_yaml};
use crate::limits::{Removal, reject_removed_option};
use crate::options::emitter_indent;
use fast_yaml_core::{DumpBudget, DumpDocument, DumpError, Layout, MaxOutputBytes};
use napi::{Env, Result as NapiResult, bindgen_prelude::*};
use napi_derive::napi;

/// Raises `result`'s error as a JS exception, returning a placeholder JS never observes.
///
/// An `Err` returned from a `#[napi]` function reaches JS as a returned value instead of a
/// thrown exception, so every fallible dump path routes through here.
fn throw_or_default<T: Default>(env: Env, result: napi::Result<T>) -> napi::Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(e) => {
            env.throw_error(&e.reason, Some(e.status.as_ref()))?;
            Ok(T::default())
        }
    }
}

/// Fails when `output` is larger than [`MaxOutputBytes::DEFAULT`].
fn check_output_size(output: String) -> napi::Result<String> {
    MaxOutputBytes::DEFAULT
        .check(output.len())
        .map_err(|kind| napi::Error::from_reason(kind.to_string()))?;
    Ok(output)
}

fn emitter_config(opts: &DumpOptions) -> NapiResult<fast_yaml_core::EmitterConfig> {
    reject_removed_option("width", opts.width.is_some(), Removal::Dropped)?;
    reject_removed_option(
        "allowUnicode",
        opts.allow_unicode.is_some(),
        Removal::Dropped,
    )?;
    Ok(fast_yaml_core::EmitterConfig::new()
        .with_indent(emitter_indent(opts.indent)?)
        .with_layout(Layout::from_flow_flag(opts.default_flow_style))
        .with_explicit_start(opts.explicit_start.unwrap_or(false)))
}

fn emit_error(e: impl std::fmt::Display) -> napi::Error {
    napi::Error::from_reason(format!("YAML emit error: {e}"))
}

/// Options for YAML serialization.
#[napi(object)]
#[derive(Debug, Clone)]
pub struct DumpOptions {
    /// If true, sort object keys alphabetically (default: false)
    pub sort_keys: Option<bool>,

    /// Removed: the emitter never wrapped lines; passing it throws.
    #[napi(ts_type = "never")]
    pub width: Option<f64>,

    /// Removed: output is always unicode; passing it throws.
    #[napi(ts_type = "never")]
    pub allow_unicode: Option<bool>,

    /// Indentation width in spaces (default: 2).
    /// Must be an integer in 1-9; other values throw.
    pub indent: Option<f64>,

    /// Collection style (default: null).
    /// - true: flow style (inline: [...], {...})
    /// - false or null: block style (multi-line)
    pub default_flow_style: Option<bool>,

    /// Add explicit document start marker `---` (default: false).
    pub explicit_start: Option<bool>,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            sort_keys: Some(false),
            indent: Some(2.0),
            width: None,
            allow_unicode: None,
            default_flow_style: None,
            explicit_start: Some(false),
        }
    }
}

/// Serialize a JavaScript object to a YAML string.
///
/// This is equivalent to js-yaml's `safeDump()` and `PyYAML`'s `safe_dump()`.
///
/// # Arguments
///
/// * `data` - A JavaScript object to serialize (Object, Array, Set, Map, string, number, boolean, null)
/// * `options` - Optional serialization options
///
/// # Returns
///
/// A YAML string representation of the object
///
/// # Objects
///
/// Only the own enumerable string keys of an object are written, in `Object.keys` order, so
/// inherited properties never appear. An object whose prototype is neither `null` nor an
/// `Object.prototype` (a class instance, a `URL`) and that has no such key is an error instead
/// of an empty mapping.
///
/// # Sets and maps
///
/// A `Set` is written as a `!!set` and a `Map` as a mapping. `safeLoad` reads a `!!set` back as an
/// object with `null` values (js-yaml's form), so the mapping is one-way.
///
/// # Errors
///
/// Throws an error if the object contains non-serializable types or an instance without own
/// enumerable properties, or if two `Set` members or `Map` keys are the same YAML value. It also
/// throws if a string or key holds a lone surrogate (the message gives its UTF-16 position in that
/// string), or if an object is tagged `Set` or `Map` without being one, a `Proxy` of one included.
///
/// # Example
///
/// ```javascript
/// const { safeDump } = require('fastyaml-rs');
///
/// const yaml = safeDump({ name: 'test', value: 123 });
/// console.log(yaml); // YAML mapping
/// ```
#[napi(catch_unwind)]
pub fn safe_dump(
    env: Env,
    data: Unknown<'static>,
    options: Option<DumpOptions>,
) -> napi::Result<String> {
    let opts = options.unwrap_or_default();
    throw_or_default(env, dump_one(env, data, &opts))
}

fn dump_one(env: Env, data: Unknown, opts: &DumpOptions) -> napi::Result<String> {
    let mut budget = DumpBudget::default();
    let mut document = js_to_yaml(env, data, &mut budget)?;
    if opts.sort_keys.unwrap_or(false) {
        document.sort_keys();
    }
    let output = fast_yaml_core::Emitter::emit_document_str(&document, &emitter_config(opts)?)
        .map_err(emit_error)?;
    check_output_size(output)
}

/// Serialize multiple JavaScript objects to a YAML string with document separators.
///
/// This is equivalent to js-yaml's `safeDumpAll()` and `PyYAML`'s `safe_dump_all()`.
///
/// # Arguments
///
/// * `documents` - An array of JavaScript objects to serialize
/// * `options` - Optional serialization options
///
/// # Returns
///
/// A YAML string with multiple documents separated by "---"
///
/// Objects are written as `safeDump` writes them: own enumerable string keys only.
///
/// # Errors
///
/// Throws an error if:
/// - Any object cannot be serialized
/// - A string or key holds a lone surrogate (the message gives its UTF-16 position in that string)
/// - An object is tagged `Set` or `Map` without being one, a `Proxy` of one included
/// - Total output size exceeds 100 MiB limit
///
/// # Security
///
/// Maximum output size is limited to 100 MiB to prevent memory exhaustion.
///
/// # Example
///
/// ```javascript
/// const { safeDumpAll } = require('fastyaml-rs');
///
/// const yaml = safeDumpAll([{ a: 1 }, { b: 2 }]);
/// console.log(yaml); // YAML documents
/// ```
#[napi(catch_unwind)]
pub fn safe_dump_all(
    env: Env,
    #[napi(ts_arg_type = "Array<unknown>")] documents: Array<'static>,
    options: Option<DumpOptions>,
) -> napi::Result<String> {
    let opts = options.unwrap_or_default();
    throw_or_default(env, dump_many(env, documents, &opts))
}

fn dump_many(env: Env, documents: Array, opts: &DumpOptions) -> napi::Result<String> {
    let mut budget = DumpBudget::default();
    let count = documents.len();
    // Charged before any conversion, so a huge or sparse array fails without being copied. The
    // first document is the free root, as in `safeDump`.
    budget
        .charge_nodes(count.saturating_sub(1) as usize)
        .map_err(|kind| napi::Error::from_reason(DumpError::Limit(kind).to_string()))?;
    let mut converted: Vec<DumpDocument> = Vec::with_capacity(count as usize);
    let mut dumper = JsDumper::new(env);
    for index in 0..count {
        let doc: Unknown = documents.get(index)?.ok_or_else(|| {
            napi::Error::from_reason("internal error: document index out of range")
        })?;
        let mut document = dumper.convert(doc, &mut budget)?;
        if opts.sort_keys.unwrap_or(false) {
            document.sort_keys();
        }
        converted.push(document);
    }
    let output = fast_yaml_core::Emitter::emit_documents_str(&converted, &emitter_config(opts)?)
        .map_err(emit_error)?;
    check_output_size(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_check_output_size() {
        assert!(check_output_size("ok".to_string()).is_ok());
        let over = "x".repeat(MaxOutputBytes::DEFAULT.get() + 1);
        assert!(check_output_size(over).is_err());
    }

    #[test]
    fn test_dump_options_default() {
        let opts = DumpOptions::default();
        assert_eq!(opts.sort_keys, Some(false));
        assert_eq!(opts.indent, Some(2.0));
        assert_eq!(opts.default_flow_style, None);
        assert_eq!(opts.explicit_start, Some(false));
    }
}
