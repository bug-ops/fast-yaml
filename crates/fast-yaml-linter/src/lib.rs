//! YAML linter with rich diagnostics
//!
#![forbid(unsafe_code)]
#![cfg_attr(not(test), warn(clippy::string_slice, clippy::indexing_slicing))]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
//!
//! This crate provides a comprehensive YAML linting engine with:
//! - Precise error location tracking (line, column, byte offset)
//! - Rich diagnostic messages with source context
//! - Pluggable rule system for extensibility
//! - Multiple output formats (text, JSON, SARIF)
//!
//! # Examples
//!
//! ```
//! use fast_yaml_linter::formatter::Findings;
//! use fast_yaml_linter::{Formatter, Linter, TextFormatter};
//!
//! let yaml = r#"
//! name: John
//! age: 30
//! "#;
//!
//! let linter = Linter::default();
//! let source = linter.source(yaml).unwrap();
//! let diagnostics = linter.lint_source(&source).unwrap();
//!
//! let context = source.context();
//! let formatter = TextFormatter::new();
//! let output = formatter.format(Findings::FromSource {
//!     diagnostics: &diagnostics,
//!     source: &context,
//! });
//! println!("{}", output);
//! ```

mod comments;
mod context;
mod diagnostic;
mod directives;
mod echo;
mod fix;
mod lint_source;
mod linter;
mod location;
mod nodes;
mod scan;
mod set_members;
mod severity;
mod sink;
mod units;

pub mod config;
pub mod formatter;
pub mod rules;
pub mod source;
mod tokenizer;

pub use comments::{Comment, CommentKind};
pub use config::{ConfigFile, ConfigFileError};
pub use context::{LineMetadata, LintContext, MAX_CONTEXT_COLUMNS, SourceContext};
pub use diagnostic::{
    Applicability, ContextLine, Diagnostic, DiagnosticBuilder, DiagnosticCode, DiagnosticContext,
    Excerpt, Finding, Suggestion,
};
pub use fix::{Change, Edited, FixOutcome, Fixed, apply_fixes, fix_source};
pub use formatter::{Coloring, Excerpts, Formatter, TextFormatter};
pub use lint_source::LintSource;
pub use linter::{LintConfig, LintError, Linter};
pub use location::{Location, OneBased, Span};
#[cfg(feature = "schema")]
pub use rules::schema::{Schema, SchemaError, SchemaFile};
pub use severity::{ParseSeverityError, Severity};
pub use sink::DiagnosticSink;

#[cfg(feature = "json-output")]
pub use formatter::{JsonFormatter, JsonLayout};
