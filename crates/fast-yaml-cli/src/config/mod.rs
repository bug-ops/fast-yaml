//! Unified configuration module for CLI commands.
//!
//! This module provides composable configuration types that eliminate
//! duplication across commands while maintaining backward compatibility.

mod common;
mod formatter;
mod output;
#[cfg(feature = "linter")]
mod source;

pub use common::CommonConfig;
pub use formatter::FormatterConfig;
pub use output::{OutputConfig, Verbosity};
#[cfg(feature = "linter")]
pub use source::{ConfigSource, load_config_file};

// Re-export Config from fast-yaml-parallel as ParallelConfig for compatibility
pub use fast_yaml_parallel::Config as ParallelConfig;
