//! The `format` section of a config file: the style `fy format` applies.

use std::path::Path;

use fast_yaml_core::{BlankLines, FormatStyle, QuoteStyle};
use serde_norway::Value;

use crate::config::ConfigFileError;
use crate::config::config_file::TopLevelKey;
use crate::config::rules::value_kind;

/// Applies the keys of `section` over `base`, the style inherited through `extends`.
pub(super) fn apply(
    path: &Path,
    section: &Value,
    base: Option<FormatStyle>,
) -> Result<FormatStyle, ConfigFileError> {
    let invalid = |message: String| ConfigFileError::InvalidKey {
        path: path.to_owned(),
        key: TopLevelKey::Format,
        message,
    };
    let mut style = base.unwrap_or_default();
    let entries = match section {
        Value::Null => return Ok(style),
        Value::Mapping(entries) => entries,
        other => {
            return Err(invalid(format!(
                "expected a mapping, found {}",
                value_kind(other)
            )));
        }
    };
    for (key, value) in entries {
        match key.as_str() {
            Some("quote-style") => {
                style.quote = match value.as_str() {
                    Some("preserve") => QuoteStyle::Preserve,
                    Some("single") => QuoteStyle::Single,
                    Some("double") => QuoteStyle::Double,
                    _ => {
                        return Err(invalid(
                            "'quote-style' must be 'preserve', 'single' or 'double'".to_owned(),
                        ));
                    }
                };
            }
            Some("blank-lines") => {
                style.blank_lines = match (value.as_u64(), value.as_str()) {
                    (Some(0), _) => BlankLines::Strip,
                    (Some(1), _) => BlankLines::Single,
                    (_, Some("preserve")) => BlankLines::Preserve,
                    _ => {
                        return Err(invalid(
                            "'blank-lines' must be 0, 1 or 'preserve'".to_owned(),
                        ));
                    }
                };
            }
            name => {
                return Err(invalid(format!(
                    "unknown key '{}', expected 'quote-style' or 'blank-lines'",
                    name.unwrap_or_else(|| value_kind(key))
                )));
            }
        }
    }
    Ok(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply_yaml(section: &str) -> Result<FormatStyle, ConfigFileError> {
        let section: Value = serde_norway::from_str(section).unwrap();
        apply(Path::new("config.yaml"), &section, None)
    }

    #[test]
    fn invalid_sections_name_the_problem() {
        for (section, expected) in [
            ("[quote-style]", "expected a mapping"),
            ("preserve", "expected a mapping"),
            ("quote-style: backtick", "'quote-style' must be"),
            ("quote-style: 1", "'quote-style' must be"),
            ("blank-lines: 2", "'blank-lines' must be"),
            ("blank-lines: true", "'blank-lines' must be"),
        ] {
            let Err(ConfigFileError::InvalidKey { key, message, .. }) = apply_yaml(section) else {
                panic!("{section:?} was accepted");
            };
            assert_eq!(key, TopLevelKey::Format, "{section:?}");
            assert!(message.contains(expected), "{section:?}: {message}");
        }
    }
}
