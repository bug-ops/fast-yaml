//! fast-yaml-core: Core YAML 1.2.2 parser and emitter.
//!
//! This crate provides the core functionality for parsing and emitting YAML documents,
//! with a resolved [`Value`] model that does not expose the underlying parser.
//!
//! # YAML 1.2.2 Compliance
//!
//! This library implements the YAML 1.2.2 specification with the Core Schema:
//!
//! - **Null**: `~`, `null`, `Null`, `NULL`, or empty value
//! - **Boolean**: `true`/`false` (case-insensitive) - NOT yes/no/on/off (YAML 1.1)
//! - **Integer**: Decimal, `0o` octal, `0x` hexadecimal
//! - **Float**: Standard notation, `.inf`, `-.inf`, `.nan`
//! - **String**: Plain, single-quoted, double-quoted, literal (`|`), folded (`>`)
//!
//! # Examples
//!
//! Parsing YAML:
//!
//! ```
//! use fast_yaml_core::Parser;
//!
//! let yaml = "name: test\nvalue: 123";
//! let doc = Parser::parse_str(yaml)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Emitting YAML:
//!
//! ```
//! use fast_yaml_core::{Emitter, Value};
//!
//! let value = Value::String("test".to_string());
//! let yaml = Emitter::emit_str(&value)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

/// Comment detection for YAML input.
pub mod comments;
/// YAML emitter for serializing documents to strings.
pub mod emitter;
/// Byte-level input decoding with byte order mark detection.
pub mod encoding;
/// Error types for parsing and emitting operations.
pub mod error;
/// Guarded parser event stream for language bindings.
pub mod events;
pub mod fs;
pub mod host_load;
/// Validated, BOM-normalized parser input.
pub mod input;
/// Conversion of [`Value`] to the JSON data model.
#[cfg(feature = "json")]
#[cfg_attr(docsrs, doc(cfg(feature = "json")))]
pub mod json;
mod keys;
/// Resource limits (nesting depth, alias expansion) enforced while parsing.
pub mod limits;
mod marker;
/// YAML 1.1 merge key (`<<`) resolution shared by the core loader and bindings.
pub mod merge;
mod merge_check;
/// Load-time policy: key domain and repeated merge keys.
pub mod options;
/// YAML parser for deserializing strings to documents.
pub mod parser;
/// Typed 1-based source coordinates and document counters.
pub mod position;
/// YAML 1.2 core-schema scalar resolution shared by the core loader and bindings.
pub mod scalar;
mod scan_guard;
/// Resolved value types representing YAML data structures.
pub mod value;

/// Streaming YAML formatter module.
///
/// Provides high-performance formatting by processing parser events directly
/// without building an intermediate DOM representation.
pub mod streaming;

pub use comments::{CommentScanner, find_comments, has_comments, has_comments_normalized};
pub use emitter::{
    DumpDocument, DumpError, Emitter, EmitterConfig, Failure, HostShape, HostTracker, HostWalker,
    Layout, Step, walk_host,
};
pub use encoding::{
    DecodeError, EncodingEvidence, UnsupportedEncoding, decode_input, decode_input_owned,
};
pub use error::{
    EmitError, EmitResult, ParseError, ParseResult, SyntaxError, UnsupportedCommentKind,
};
pub use events::ScalarStyle;
pub use input::NormalizedInput;
#[cfg(feature = "json")]
#[cfg_attr(docsrs, doc(cfg(feature = "json")))]
pub use json::{JsonError, value_to_json};
pub use keys::{KeyError, KeyGuard, KeyKind};
pub use limits::{
    DumpBudget, Indent, InputTooLarge, LimitKind, LimitRangeError, MaxAliasBytes, MaxDepth,
    MaxDocuments, MaxDumpNodes, MaxInputBytes, MaxOutputBytes, MaxScanAhead, MaxTagBytes,
    ParseLimits, StreamBudget,
};
pub use merge::{MergeError, MergeSource, MergeTarget, NodeRole, merge_into};
pub use options::{DuplicateMergeKeys, KeyDomain, LoadOptions, SetValues};
pub use parser::{Parser, strip_bom};
pub use position::{DocumentCount, DocumentIndex, LineCount, OneBased, SourcePosition};
pub use scalar::{BigIntRef, IntRadix, ResolvedScalar, resolve_scalar};
pub use streaming::{BlankLines, CommentPolicy, FormatStyle, QuoteStyle};
pub use value::{BigInt, Float, Mapping, Set, Value};
