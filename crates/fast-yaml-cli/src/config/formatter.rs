//! Formatter configuration for YAML formatting.

use fast_yaml_core::{
    EmitterConfig, FormatStyle, Indent, MaxDepth, MaxDocuments, MaxScanAhead, ParseLimits,
};

#[cfg(feature = "linter")]
use super::{ConfigSource, load_config_file};
use crate::error::Result;
use crate::io::input::InputOrigin;

/// Configuration for YAML formatting.
///
/// Controls indentation and the parser limits for formatting operations.
#[derive(Debug, Clone)]
pub struct FormatterConfig {
    indent: Indent,
    parse_limits: ParseLimits,
    style: FormatStyle,
    #[cfg(feature = "linter")]
    config_source: ConfigSource,
}

impl FormatterConfig {
    /// Creates a new formatter configuration with default values.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the indentation width.
    #[must_use]
    pub const fn with_indent(mut self, indent: Indent) -> Self {
        self.indent = indent;
        self
    }

    /// Sets the maximum nesting depth.
    #[must_use]
    pub const fn with_max_depth(mut self, max_depth: MaxDepth) -> Self {
        self.parse_limits.max_depth = max_depth;
        self
    }

    /// Sets the maximum document count per stream.
    #[must_use]
    pub const fn with_max_documents(mut self, max_documents: MaxDocuments) -> Self {
        self.parse_limits.max_documents = max_documents;
        self
    }

    /// Sets the scan-ahead limit.
    #[must_use]
    pub const fn with_max_scan_ahead(mut self, max_scan_ahead: MaxScanAhead) -> Self {
        self.parse_limits.max_scan_ahead = max_scan_ahead;
        self
    }

    /// Sets where the config file of `--config` / `--no-config` comes from.
    #[cfg(feature = "linter")]
    #[must_use]
    pub fn with_config_source(mut self, source: ConfigSource) -> Self {
        self.config_source = source;
        self
    }

    /// Returns the configuration with the style of the `format:` section of the config file.
    ///
    /// Without the `linter` feature there are no config files and the defaults stay.
    ///
    /// # Errors
    ///
    /// Returns an error if the config file cannot be read or is invalid.
    #[cfg_attr(
        not(feature = "linter"),
        expect(
            clippy::unnecessary_wraps,
            reason = "only config files can fail to load"
        )
    )]
    pub fn with_file_style(&self, origin: &InputOrigin, verbose: bool) -> Result<Self> {
        #[cfg_attr(
            not(feature = "linter"),
            expect(unused_mut, reason = "only config files change the style")
        )]
        let mut config = self.clone();
        #[cfg(feature = "linter")]
        {
            let file = load_config_file(self.config_source.clone(), origin, verbose)?;
            config.style = file.format.unwrap_or_default();
        }
        #[cfg(not(feature = "linter"))]
        let _ = (origin, verbose);
        Ok(config)
    }

    /// Converts to `EmitterConfig` for fast-yaml-core.
    #[must_use]
    pub fn to_emitter_config(&self) -> EmitterConfig {
        EmitterConfig::new()
            .with_indent(self.indent)
            .with_parse_limits(self.parse_limits)
            .with_style(self.style)
    }
}

impl Default for FormatterConfig {
    fn default() -> Self {
        Self {
            indent: Indent::DEFAULT,
            parse_limits: ParseLimits::default(),
            style: FormatStyle::default(),
            #[cfg(feature = "linter")]
            config_source: ConfigSource::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indent(n: usize) -> Indent {
        Indent::new(n).unwrap()
    }

    #[test]
    fn test_to_emitter_config_carries_every_setting() {
        let depth = MaxDepth::new(7).unwrap();
        let scan = MaxScanAhead::new(99).unwrap();
        let emitter = FormatterConfig::new()
            .with_indent(indent(4))
            .with_max_depth(depth)
            .with_max_scan_ahead(scan)
            .to_emitter_config();
        assert_eq!(emitter.indent.get(), 4);
        assert_eq!(emitter.parse_limits.max_depth, depth);
        assert_eq!(emitter.parse_limits.max_scan_ahead, scan);
    }
}
