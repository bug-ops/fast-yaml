//! YAML parsing functions for Node.js.
//!
//! This module provides safe YAML parsing functions that convert YAML strings
//! to JavaScript objects.

use crate::Schema;
use crate::graph_loader::{Wanted, load_yaml};
use crate::limits::parse_limits;
use crate::text::{decode_argument, read_argument};
use fast_yaml_core::limits::MaxInputBytes;
use napi::{Env, bindgen_prelude::*};
use napi_derive::napi;

/// Options for YAML parsing (js-yaml compatible).
#[napi(object)]
#[derive(Debug, Default)]
pub struct LoadOptions {
    /// YAML schema to use for parsing (default: `SafeSchema`).
    /// Currently all schemas behave as `SafeSchema` (safe by default).
    pub schema: Option<Schema>,

    /// Name of the input. Errors about the document (syntax, keys, limits) are thrown as
    /// `<filename>: <message>`; unset or empty leaves the message as it is.
    pub filename: Option<Utf16String>,

    /// Allow duplicate keys in mappings (default: true).
    /// Note: fast-yaml always allows duplicates; this is for API compatibility.
    pub allow_duplicate_keys: Option<bool>,

    /// Maximum collection nesting depth (integer, 1..=512, default: 256); flow collections (`[]`, `{}`) stop at 255 levels whatever this is.
    /// Stack note: the calling thread needs about 1 MiB of stack at depth 512 (roughly 980 KiB measured in release); on stacks of 512 KiB or less (e.g. a worker with stackSizeMb 0.5) the process can abort and the overflow cannot be caught, while the default 256 is safe. The emitter keeps its own fixed depth of 256, so data parsed deeper may fail to dump.
    pub max_depth: Option<f64>,

    /// Maximum estimated bytes produced by alias expansion per call (integer,
    /// 1..=1073741824, default: 67108864). Host objects cost several times the estimate.
    pub max_alias_bytes: Option<f64>,

    /// Maximum characters the parser may read past the last node it reported (integer,
    /// 1..=1073741824, default: 4194304). A flow collection at the root or in a `- ` entry, one
    /// scalar, or a run of comments longer than this is rejected; parser memory is bounded by
    /// about 190 times this value.
    pub max_scan_ahead: Option<f64>,

    /// Maximum number of documents in the stream (integer, 1..=10000000, default: 100000).
    pub max_documents: Option<f64>,
}

impl LoadOptions {
    fn parse_limits(&self) -> napi::Result<fast_yaml_core::limits::ParseLimits> {
        parse_limits(
            self.max_depth,
            self.max_alias_bytes,
            self.max_scan_ahead,
            self.max_documents,
        )
    }

    fn source_name(&self) -> napi::Result<SourceName> {
        self.filename
            .as_ref()
            .map(|units| decode_argument(units, "filename"))
            .transpose()
            .map(SourceName)
    }
}

/// The `filename` option, which names the input in errors about the document.
#[derive(Debug)]
struct SourceName(Option<String>);

impl SourceName {
    fn locate(&self, message: String) -> String {
        match &self.0 {
            Some(name) if !name.is_empty() => format!("{name}: {message}"),
            _ => message,
        }
    }
}

/// Return a JS `undefined` sentinel after calling `env.throw_error`.
///
/// After `env.throw_error`, NAPI-RS discards the return value and propagates the pending
/// JS exception. The sentinel `undefined` is never observed by JavaScript callers.
#[inline]
fn throw_and_undefined<'env>(env: &'env Env, msg: &str) -> napi::Result<Unknown<'env>> {
    env.throw_error(msg, None)?;
    ().into_unknown(env)
}

/// Parse a YAML string and return a JavaScript object.
///
/// This is equivalent to js-yaml's `safeLoad()` and `PyYAML`'s `safe_load()`.
///
/// # Arguments
///
/// * `yaml_str` - A YAML document as a string
/// * `options` - Optional parsing options; `maxDepth`, `maxAliasBytes`, `maxScanAhead` and `maxDocuments` raise or lower the resource limits
///
/// # Returns
///
/// The parsed YAML document as JavaScript objects (Object, Array, string, number, boolean, null).
/// A `!!set` loads as an object whose members are keys with `null` values, like js-yaml.
/// Every alias is the very object of its anchor, and a recursive alias (`&a [*a]`) builds a
/// cycle, which `JSON.stringify` rejects.
///
/// # Errors
///
/// Throws an error if:
/// - The YAML is invalid
/// - A `!!set` member has a non-null value, a `<<` key is repeated in one mapping, or two keys differ in
///   YAML but share a JavaScript property name (`1` and `"1"`); the message carries the position
/// - Input exceeds size limit (100 MiB)
/// - The input or `options.filename` holds a lone surrogate (`InvalidArg`; the message gives its
///   UTF-16 position)
///
/// Messages about the document start with `<filename>: ` when `options.filename` is set.
///
/// # Security
///
/// Maximum input size is limited to 100 MiB to prevent denial-of-service attacks.
///
/// # Example
///
/// ```javascript
/// const { safeLoad } = require('fastyaml-rs');
///
/// const data = safeLoad(['name: test', 'value: 123'].join(String.fromCharCode(10)));
/// console.log(data); // { name: 'test', value: 123 }
/// ```
#[napi(catch_unwind)]
pub fn safe_load<'env>(
    env: &'env Env,
    #[napi(ts_arg_type = "string")] yaml_str: Unknown<'env>,
    options: Option<LoadOptions>,
) -> napi::Result<Unknown<'env>> {
    let yaml_str = read_argument(yaml_str, "yamlStr")?;
    let options = options.unwrap_or_default();
    let source = options.source_name()?;
    let limits = match options.parse_limits() {
        Ok(l) => l,
        Err(e) => return throw_and_undefined(env, &e.reason),
    };
    // Validate input size to prevent DoS attacks
    if let Err(e) = MaxInputBytes::DEFAULT.check(yaml_str.len()) {
        return throw_and_undefined(env, &source.locate(e.to_string()));
    }

    match load_yaml(env, &yaml_str, limits, Wanted::First) {
        // The first document, or null when there is none
        Ok(documents) => documents
            .into_iter()
            .next()
            .map_or_else(|| Null.into_unknown(env), Ok),
        Err(e) => throw_and_undefined(env, &source.locate(e.message())),
    }
}

/// Parse a YAML string containing multiple documents.
///
/// This is equivalent to js-yaml's `safeLoadAll()` and `PyYAML`'s `safe_load_all()`.
///
/// # Arguments
///
/// * `yaml_str` - A YAML string potentially containing multiple documents
/// * `options` - Optional parsing options; `maxDepth`, `maxAliasBytes`, `maxScanAhead` and `maxDocuments` raise or lower the resource limits
///
/// # Returns
///
/// An array of parsed JavaScript objects
///
/// # Errors
///
/// Throws an error if:
/// - The YAML is invalid
/// - Input exceeds size limit (100 MiB)
/// - The input or `options.filename` holds a lone surrogate (`InvalidArg`; the message gives its
///   UTF-16 position)
/// - `maxDepth`, `maxAliasBytes`, `maxScanAhead` or `maxDocuments` is not an integer within its range
///
/// Messages about the document start with `<filename>: ` when `options.filename` is set.
///
/// # Security
///
/// Maximum input size is limited to 100 MiB to prevent denial-of-service attacks.
///
/// # Example
///
/// ```javascript
/// const { safeLoadAll } = require('fastyaml-rs');
///
/// const docs = safeLoadAll(['---', 'foo: 1', '---', 'bar: 2'].join(String.fromCharCode(10)));
/// console.log(docs); // [{ foo: 1 }, { bar: 2 }]
/// ```
#[napi(catch_unwind)]
pub fn safe_load_all<'env>(
    env: &'env Env,
    #[napi(ts_arg_type = "string")] yaml_str: Unknown<'env>,
    options: Option<LoadOptions>,
) -> napi::Result<Vec<Unknown<'env>>> {
    let yaml_str = read_argument(yaml_str, "yamlStr")?;
    let options = options.unwrap_or_default();
    let source = options.source_name()?;
    let limits = match options.parse_limits() {
        Ok(l) => l,
        Err(e) => {
            env.throw_error(&e.reason, None)?;
            return Ok(Vec::new());
        }
    };
    // Validate input size to prevent DoS attacks
    if let Err(e) = MaxInputBytes::DEFAULT.check(yaml_str.len()) {
        env.throw_error(&source.locate(e.to_string()), None)?;
        return Ok(Vec::new());
    }

    load_yaml(env, &yaml_str, limits, Wanted::All).or_else(|e| {
        env.throw_error(&source.locate(e.message()), None)?;
        Ok(Vec::new())
    })
}

/// Parse a YAML string with options (js-yaml compatible).
///
/// This is the js-yaml compatible `load()` function that accepts an options object.
/// Currently all schemas behave as `SafeSchema` (safe by default).
///
/// # Arguments
///
/// * `yaml_str` - A YAML document as a string
/// * `options` - Optional parsing options (schema, filename, etc.)
///
/// # Returns
///
/// The parsed YAML document as JavaScript objects
///
/// # Errors
///
/// Throws an error if:
/// - The YAML is invalid
/// - Input exceeds size limit (100 MiB)
/// - The input or `options.filename` holds a lone surrogate (`InvalidArg`)
///
/// Messages about the document start with `<filename>: ` when `options.filename` is set.
///
/// # Example
///
/// ```javascript
/// const { load } = require('fastyaml-rs');
///
/// const data = load('name: test', { schema: 'SafeSchema' });
/// console.log(data); // { name: 'test' }
/// ```
#[napi(catch_unwind)]
pub fn load<'env>(
    env: &'env Env,
    #[napi(ts_arg_type = "string")] yaml_str: Unknown<'env>,
    options: Option<LoadOptions>,
) -> napi::Result<Unknown<'env>> {
    // Schema is ignored (safe by default); limits are honoured
    safe_load(env, yaml_str, options)
}

/// Parse a YAML string containing multiple documents with options (js-yaml compatible).
///
/// This is the js-yaml compatible `loadAll()` function that accepts an options object.
/// Currently all schemas behave as `SafeSchema` (safe by default).
///
/// # Arguments
///
/// * `yaml_str` - A YAML string potentially containing multiple documents
/// * `options` - Optional parsing options (schema, filename, etc.)
///
/// # Returns
///
/// An array of parsed JavaScript objects
///
/// # Errors
///
/// Throws an error if:
/// - The YAML is invalid
/// - Input exceeds size limit (100 MiB)
/// - The input or `options.filename` holds a lone surrogate (`InvalidArg`)
///
/// Messages about the document start with `<filename>: ` when `options.filename` is set.
///
/// # Example
///
/// ```javascript
/// const { loadAll } = require('fastyaml-rs');
///
/// const docs = loadAll(['---', 'foo: 1', '---', 'bar: 2'].join(String.fromCharCode(10)), { schema: 'SafeSchema' });
/// console.log(docs); // [{ foo: 1 }, { bar: 2 }]
/// ```
#[napi(catch_unwind)]
pub fn load_all<'env>(
    env: &'env Env,
    #[napi(ts_arg_type = "string")] yaml_str: Unknown<'env>,
    options: Option<LoadOptions>,
) -> napi::Result<Vec<Unknown<'env>>> {
    // Schema is ignored (safe by default); limits are honoured
    safe_load_all(env, yaml_str, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fast_yaml_core::{Parser, Value};

    #[test]
    fn test_parse_simple() {
        let yaml = "name: test\nvalue: 123";
        let docs: Vec<Value> = Parser::parse_all(yaml).unwrap();
        assert_eq!(docs.len(), 1);
    }

    #[test]
    fn test_parse_multi_document() {
        let yaml = "---\nfoo: 1\n---\nbar: 2";
        let docs: Vec<Value> = Parser::parse_all(yaml).unwrap();
        assert_eq!(docs.len(), 2);
    }

    #[test]
    fn test_parse_invalid() {
        let yaml = "invalid: [\n";
        let result = Parser::parse_all(yaml);
        assert!(result.is_err());
    }

    #[test]
    fn test_load_options_default() {
        let opts = LoadOptions::default();
        assert!(opts.schema.is_none());
        assert!(opts.filename.is_none());
        assert!(opts.allow_duplicate_keys.is_none());
        assert!(opts.max_depth.is_none());
        assert!(opts.max_alias_bytes.is_none());
        assert!(opts.max_scan_ahead.is_none());
        assert!(opts.max_documents.is_none());
    }

    #[test]
    fn test_load_options_with_values() {
        let opts = LoadOptions {
            schema: Some(Schema::SafeSchema),
            filename: Some(Utf16String::from("test.yaml".to_string())),
            allow_duplicate_keys: Some(true),
            ..Default::default()
        };
        assert_eq!(opts.schema, Some(Schema::SafeSchema));
        assert_eq!(
            opts.source_name().unwrap().locate("x".into()),
            "test.yaml: x"
        );
        assert_eq!(opts.allow_duplicate_keys, Some(true));
    }
}
