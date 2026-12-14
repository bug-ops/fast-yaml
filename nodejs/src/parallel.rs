//! Parallel YAML processing for Node.js.
//!
//! Provides multi-threaded parsing for large multi-document YAML files.

#![expect(
    clippy::needless_pass_by_value,
    reason = "napi hands arguments over by value, and it copies item attributes onto its glue, where a per-function expectation stays unfulfilled"
)]

use crate::graph_loader::{LoadError, Wanted, load_tapes, load_yaml};
use crate::limits::{Removal, max_input_bytes, parse_limits, reject_removed_option, workers};
use crate::options::{U32_MAX, checked_opt_uint};
use crate::parser::is_blank;
use fast_yaml_core::events::EventTape;
use fast_yaml_core::{LimitKind, ParseError};
use fast_yaml_parallel::{
    Config as RustParallelConfig, ParallelPlan, parse_parallel_tapes, plan_parallel_load,
};
use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Unknown, panic_to_error},
};
use napi_derive::napi;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Configuration for parallel YAML processing.
///
/// Controls thread pool size, chunking thresholds, and resource limits.
///
/// # Example
///
/// ```javascript
/// const { parseParallel, ParallelConfig } = require('fastyaml-rs');
///
/// const config = {
///   threadCount: 8,
///   maxInputBytes: 200 * 1024 * 1024
/// };
/// const docs = parseParallel(yamlString, config);
/// ```
#[napi(object)]
#[derive(Debug, Clone, Default)]
pub struct ParallelConfig {
    /// Thread pool size (omit = CPU count capped at 128, 0 = sequential, 1..=128 = fixed pool).
    pub thread_count: Option<f64>,

    /// Minimum bytes per chunk (default: 4096).
    pub min_chunk_size: Option<f64>,

    /// Maximum total input size in bytes (integer, 1..=1073741824, default: 104857600).
    pub max_input_bytes: Option<f64>,

    /// Removed: renamed to `maxInputBytes`; passing it throws.
    #[napi(ts_type = "never")]
    pub max_input_size: Option<f64>,

    /// Maximum number of documents allowed (integer, 1..=10000000, default: 100000).
    pub max_documents: Option<f64>,

    /// Maximum collection nesting depth (integer, 1..=512, default: 256); flow collections (`[]`, `{}`) stop at 255 levels whatever this is.
    /// Stack note: the calling thread needs about 1 MiB of stack at depth 512 (roughly 980 KiB measured in release); on stacks of 512 KiB or less (e.g. a worker with stackSizeMb 0.5) the process can abort and the overflow cannot be caught, while the default 256 is safe. The emitter keeps its own fixed depth of 256, so data parsed deeper may fail to dump.
    pub max_depth: Option<f64>,

    /// Maximum estimated alias-expansion bytes, shared across chunks of one call (integer,
    /// 1..=1073741824, default: 67108864).
    pub max_alias_bytes: Option<f64>,

    /// Maximum characters the parser may read past the last node it reported (integer,
    /// 1..=1073741824, default: 4194304). A flow collection at the root or in a `- ` entry, one
    /// scalar, or a run of comments longer than this is rejected; parser memory is bounded by
    /// about 190 times this value.
    pub max_scan_ahead: Option<f64>,
}

/// Maps a load failure to a JS error, worded like the sequential loaders; the document cap is an
/// argument error.
fn load_error(error: &LoadError) -> napi::Error {
    match error {
        LoadError::Parse(ParseError::LimitExceeded {
            kind: LimitKind::Documents(_),
            ..
        }) => napi::Error::new(napi::Status::InvalidArg, error.message()),
        LoadError::Parse(_) => napi::Error::from_reason(error.message()),
        LoadError::Host(host) => napi::Error::new(host.status, host.reason.clone()),
    }
}

/// Maps a failure before any event is read.
fn parallel_error(error: fast_yaml_parallel::Error) -> napi::Error {
    match error {
        fast_yaml_parallel::Error::Parse { source, .. } => load_error(&LoadError::Parse(source)),
        other => napi::Error::from_reason(other.to_string()),
    }
}

/// Records the events of every chunk; a blank stream has none, like `safeLoadAll`.
fn record(input: &str, config: &RustParallelConfig) -> napi::Result<Vec<EventTape>> {
    let tapes = parse_parallel_tapes(input, config).map_err(parallel_error)?;
    Ok(if is_blank(input) { Vec::new() } else { tapes })
}

/// [`record`], unless the input can be loaded directly on this thread.
fn plan(input: &str, config: &RustParallelConfig) -> napi::Result<ParallelPlan> {
    if is_blank(input) {
        return record(input, config).map(ParallelPlan::Tapes);
    }
    plan_parallel_load(input, config).map_err(parallel_error)
}

impl ParallelConfig {
    /// Convert to Rust parallel config with validation.
    fn to_rust_config(&self) -> napi::Result<RustParallelConfig> {
        let workers = workers("threadCount", self.thread_count)?;
        let min_chunk_size = checked_opt_uint("minChunkSize", self.min_chunk_size, 1, U32_MAX)?;

        let mut config = RustParallelConfig::new().with_workers(workers);
        reject_removed_option(
            "maxInputSize",
            self.max_input_size.is_some(),
            Removal::RenamedTo("maxInputBytes"),
        )?;
        config = config.with_max_input_bytes(max_input_bytes(self.max_input_bytes)?);
        // The parallel API has no chunk-size bounds; minChunkSize maps to the sequential threshold.
        if let Some(size) = min_chunk_size {
            config = config.with_sequential_threshold(size);
        }

        Ok(config.with_parse_limits(parse_limits(
            self.max_depth,
            self.max_alias_bytes,
            self.max_scan_ahead,
            self.max_documents,
        )?))
    }
}

/// Widens a value to `Unknown<'static>` for `Task::JsValue`, which cannot carry an env lifetime.
///
/// # Safety
///
/// The result must become a raw `napi_value` inside the `Task::resolve` call that created `v`:
/// napi-rs converts it before that call's handle scope closes, so the handle never outlives the
/// env.
#[inline]
#[expect(
    clippy::allow_attributes,
    reason = "the attribute below is pinned verbatim by the allowlist in scripts/"
)]
#[allow(unsafe_code, reason = "lifetime-only transmute, see contract")]
unsafe fn to_static(v: Unknown<'_>) -> Unknown<'static> {
    // SAFETY: lifetime-only change; the caller upholds the contract above.
    unsafe { std::mem::transmute::<Unknown<'_>, Unknown<'static>>(v) }
}

/// Parse multi-document YAML in parallel (synchronous).
///
/// Automatically splits YAML documents at '---' boundaries and
/// processes them in parallel using Rayon thread pool.
///
/// # Arguments
///
/// * `yaml_str` - YAML source potentially containing multiple documents
/// * `config` - Optional parallel processing configuration
///
/// # Returns
///
/// Array of parsed YAML documents
///
/// # Errors
///
/// Throws if parsing fails or limits exceeded
///
/// # Performance
///
/// - Single document: Falls back to sequential parsing
/// - Multi-document: 2-3x faster on 4-8 core systems
/// - Use for files > 1MB with multiple documents
///
/// # Example
///
/// ```javascript
/// const { parseParallel } = require('fastyaml-rs');
///
/// const yaml = ['---', 'foo: 1', '---', 'bar: 2', '---', 'baz: 3'].join(String.fromCharCode(10));
/// const docs = parseParallel(yaml);
/// console.log(docs.length); // 3
/// ```
#[napi(catch_unwind)]
pub fn parse_parallel(
    env: &Env,
    yaml_str: String,
    config: Option<ParallelConfig>,
) -> napi::Result<Vec<Unknown<'_>>> {
    // Convert config
    let rust_config = match config.unwrap_or_default().to_rust_config() {
        Ok(c) => c,
        Err(e) => {
            env.throw_error(&e.reason, Some(e.status.as_ref()))?;
            return Ok(Vec::new());
        }
    };

    let plan = match plan(&yaml_str, &rust_config) {
        Ok(plan) => plan,
        Err(e) => {
            let code = (e.status != napi::Status::GenericFailure).then(|| e.status.as_ref());
            env.throw_error(&e.reason, code)?;
            return Ok(Vec::new());
        }
    };

    let loaded = match plan {
        ParallelPlan::Direct => load_yaml(env, &yaml_str, rust_config.parse_limits(), Wanted::All),
        ParallelPlan::Tapes(tapes) => load_tapes(env, tapes),
    };
    loaded.or_else(|e| {
        match &e {
            LoadError::Host(host) => env.throw_error(&host.to_string(), None)?,
            LoadError::Parse(_) => {
                let e = load_error(&e);
                let code = (e.status != napi::Status::GenericFailure).then(|| e.status.as_ref());
                env.throw_error(&e.reason, code)?;
            }
        }
        Ok(Vec::new())
    })
}

// -------------------------------------------------------------------------
// Async Task for non-blocking parallel parsing
// -------------------------------------------------------------------------

/// Task for async parallel parsing.
pub struct ParseParallelTask {
    yaml_str: String,
    config: ParallelConfig,
}

impl Task for ParseParallelTask {
    type Output = Vec<EventTape>;
    type JsValue = Vec<Unknown<'static>>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        contain_panic(|| {
            // Validate config in compute phase to properly return errors to user
            let rust_config = self.config.to_rust_config()?;

            record(&self.yaml_str, &rust_config)
        })
    }

    #[expect(
        clippy::allow_attributes,
        reason = "the attribute below is pinned verbatim by the allowlist in scripts/"
    )]
    #[allow(unsafe_code, reason = "calls to_static; SAFETY comment at the call")]
    fn resolve(&mut self, env: Env, output: Self::Output) -> napi::Result<Self::JsValue> {
        contain_panic(|| {
            let documents = load_tapes(&env, output).map_err(|e| load_error(&e))?;
            Ok(documents
                .into_iter()
                // SAFETY: each value is created and returned inside this `resolve` call, which
                // napi-rs converts to raw values before the call's handle scope closes.
                .map(|js| unsafe { to_static(js) })
                .collect())
        })
    }
}

/// Task that panics in `compute`, used to verify worker-thread panic containment.
#[cfg(feature = "test-panic")]
pub struct PanicTask;

#[cfg(feature = "test-panic")]
impl Task for PanicTask {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> napi::Result<Self::Output> {
        contain_panic(|| panic!("test-panic: intentional async panic"))
    }

    fn resolve(&mut self, _env: Env, _output: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(())
    }
}

/// Runs `f`, converting a panic into a JS-visible error.
///
/// `AsyncTask` phases run outside the `#[napi(catch_unwind)]` trampolines, where an
/// unwinding panic would abort the Node process.
pub fn contain_panic<T>(f: impl FnOnce() -> napi::Result<T>) -> napi::Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(panic_to_error)?
}

/// Parse multi-document YAML in parallel (asynchronous).
///
/// Non-blocking version that runs parsing on Node.js worker thread pool.
/// Useful for keeping the event loop responsive during large file parsing.
///
/// # Arguments
///
/// * `yaml_str` - YAML source potentially containing multiple documents
/// * `config` - Optional parallel processing configuration
///
/// # Returns
///
/// Promise resolving to array of parsed YAML documents
///
/// # Example
///
/// ```javascript
/// const { parseParallelAsync } = require('fastyaml-rs');
///
/// const yaml = ['---', 'foo: 1', '---', 'bar: 2'].join(String.fromCharCode(10));
/// const docs = await parseParallelAsync(yaml);
/// console.log(docs); // [{ foo: 1 }, { bar: 2 }]
/// ```
#[napi(catch_unwind, ts_return_type = "Promise<Array<unknown>>")]
pub fn parse_parallel_async(
    yaml_str: String,
    config: Option<ParallelConfig>,
) -> AsyncTask<ParseParallelTask> {
    AsyncTask::new(ParseParallelTask {
        yaml_str,
        config: config.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parallel_config_default() {
        let config = ParallelConfig::default();
        assert!(config.thread_count.is_none());
        assert!(config.min_chunk_size.is_none());
    }

    #[test]
    fn test_parallel_config_validation() {
        // Valid config
        let config = ParallelConfig {
            thread_count: Some(4.0),
            min_chunk_size: Some(2048.0),
            max_input_bytes: Some(52_428_800.0),
            max_documents: Some(50_000.0),
            ..Default::default()
        };
        assert!(config.to_rust_config().is_ok());

        // Invalid thread count
        let config = ParallelConfig {
            thread_count: Some(1000.0),
            ..Default::default()
        };
        assert!(config.to_rust_config().is_err());

        // Invalid chunk size
        let config = ParallelConfig {
            min_chunk_size: Some(0.0),
            ..Default::default()
        };
        assert!(config.to_rust_config().is_err());

        // Invalid parse limits
        let config = ParallelConfig {
            max_depth: Some(-1.0),
            ..Default::default()
        };
        assert!(config.to_rust_config().is_err());
    }
}
