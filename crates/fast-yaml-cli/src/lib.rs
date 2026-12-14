//! Fast YAML CLI library components.
//!
//! This library exposes internal modules for testing and benchmarking.
//! It is not intended for public consumption - use the `fy` binary instead.

#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(test), deny(clippy::expect_used))]
#![cfg_attr(not(test), deny(clippy::panic))]
#![warn(dead_code)]

/// Color settings of terminal output
pub mod color;
/// JSON to YAML conversion
pub mod convert;
pub mod discovery;
/// Error types and exit codes for CLI operations
pub mod error;
/// Config-file selection of the files `fy lint` visits (`ignore`, `yaml-files`)
pub mod file_filter;
/// Linting of YAML embedded in Markdown
#[cfg(feature = "linter")]
pub mod markdown;
