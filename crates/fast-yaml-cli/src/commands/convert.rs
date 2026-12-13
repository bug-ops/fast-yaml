use anyhow::{Context, Result};
use fast_yaml_cli::convert::json_to_yaml;
use fast_yaml_core::limits::ParseLimits;
use fast_yaml_core::{KeyDomain, LoadOptions, Parser, value_to_json};

use crate::cli::{ConvertFormat, JsonOutput};
use crate::io::{InputSource, OutputWriter};

/// Convert command implementation
pub struct ConvertCommand {
    target_format: ConvertFormat,
    json: JsonOutput,
    limits: ParseLimits,
}

impl ConvertCommand {
    pub const fn new(target_format: ConvertFormat, json: JsonOutput, limits: ParseLimits) -> Self {
        Self {
            target_format,
            json,
            limits,
        }
    }

    /// Execute convert command
    pub fn execute(&self, input: &InputSource, output: &OutputWriter) -> Result<()> {
        match self.target_format {
            ConvertFormat::Json => self.yaml_to_json(input, output),
            ConvertFormat::Yaml => Self::json_to_yaml(input, output),
        }
    }

    /// Convert YAML to JSON
    fn yaml_to_json(&self, input: &InputSource, output: &OutputWriter) -> Result<()> {
        // Parse all YAML documents to support multi-document streams
        let options = LoadOptions::new().with_keys(KeyDomain::StringKeys);
        let docs = Parser::parse_all_with_options(input.as_str(), &self.limits, options)
            .context("Failed to parse YAML")?;

        if docs.is_empty() {
            return Err(anyhow::anyhow!("Empty YAML document"));
        }

        let json_value = if docs.len() == 1 {
            // Single document: preserve existing behaviour (plain object/value)
            value_to_json(&docs[0])?
        } else {
            // Multi-document stream: output a JSON array
            let arr: Result<Vec<_>, _> = docs.iter().map(value_to_json).collect();
            serde_json::Value::Array(arr?)
        };

        // Serialize to JSON
        let mut json_string = match self.json {
            JsonOutput::Pretty => serde_json::to_string_pretty(&json_value),
            JsonOutput::Compact => serde_json::to_string(&json_value),
        }
        .context("Failed to serialize JSON")?;

        // Add trailing newline for JSON
        json_string.push('\n');

        // Write output
        output.write(&json_string)?;

        Ok(())
    }

    /// Convert JSON to YAML
    fn json_to_yaml(input: &InputSource, output: &OutputWriter) -> Result<()> {
        output.write(&json_to_yaml(input.as_str())?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::io::OutputTarget;
    use crate::io::input::InputOrigin;

    #[cfg(any(unix, windows))]
    #[test]
    fn test_in_place_convert_refuses_a_file_swapped_after_the_read() {
        use crate::io::WriteTarget;
        use fast_yaml_core::limits::MaxInputBytes;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.yaml");
        let other = dir.path().join("repl.yaml");
        std::fs::write(&path, "a:   1\n").unwrap();
        let input = InputSource::from_file(&path, MaxInputBytes::DEFAULT).unwrap();
        std::fs::write(&other, "REPLACEMENT\n").unwrap();
        std::fs::rename(&other, &path).unwrap();
        let output = OutputWriter::for_write(WriteTarget::InPlace, &input.origin).unwrap();
        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Pretty,
            ParseLimits::default(),
        );

        let err = cmd.execute(&input, &output).unwrap_err();

        assert!(
            format!("{err:#}").contains("is not the file that was read"),
            "{err:#}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "REPLACEMENT\n");
    }

    #[test]
    fn test_yaml_to_json() {
        let input = InputSource {
            content: "name: test\nvalue: 123".to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.json");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));

        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Pretty,
            ParseLimits::default(),
        );
        let result = cmd.execute(&input, &output);
        if let Err(e) = &result {
            eprintln!("Execute error: {e}");
        }
        assert!(result.is_ok());

        let json_str = std::fs::read_to_string(&temp_path)
            .unwrap_or_else(|e| panic!("Failed to read {temp_path:?}: {e}"));
        assert!(!json_str.is_empty(), "Output file is empty!");
        let json: serde_json::Value = serde_json::from_str(&json_str)
            .unwrap_or_else(|e| panic!("Failed to parse JSON from '{json_str}': {e}"));
        assert_eq!(json["name"], "test");
        assert_eq!(json["value"], 123);
    }

    #[test]
    fn test_yaml_to_json_resolves_merge_keys() {
        let input = InputSource {
            content: "b: &b {x: 1, y: 2}\nm:\n  k: 0\n  <<: *b\n  y: 9\n".to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.json");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));

        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Compact,
            ParseLimits::default(),
        );
        cmd.execute(&input, &output).unwrap();

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&temp_path).unwrap()).unwrap();
        assert_eq!(json["m"], serde_json::json!({"x": 1, "y": 9, "k": 0}));
    }

    #[test]
    fn test_json_to_yaml() {
        let input = InputSource {
            content: r#"{"name": "test", "value": 123}"#.to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.yaml");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));

        let cmd = ConvertCommand::new(
            ConvertFormat::Yaml,
            JsonOutput::Pretty,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_ok());

        let yaml_str = std::fs::read_to_string(&temp_path).unwrap();
        assert!(yaml_str.contains("name:"));
        assert!(yaml_str.contains("value:"));
    }

    #[test]
    fn test_invalid_yaml_to_json() {
        let input = InputSource {
            content: "invalid: [".to_string(),
            origin: InputOrigin::Stdin,
        };

        let output = OutputWriter::stdout();

        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Pretty,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_err());
    }

    #[test]
    fn test_invalid_json_to_yaml() {
        let input = InputSource {
            content: "{invalid json}".to_string(),
            origin: InputOrigin::Stdin,
        };

        let output = OutputWriter::stdout();

        let cmd = ConvertCommand::new(
            ConvertFormat::Yaml,
            JsonOutput::Pretty,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_err());
    }

    #[test]
    fn test_multi_document_yaml_to_json() {
        let input = InputSource {
            content: "---\nfoo: 1\n---\nbar: 2\n---\nbaz: 3\n".to_string(),
            origin: InputOrigin::Stdin,
        };

        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.json");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));

        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Compact,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_ok());

        let json_str = std::fs::read_to_string(&temp_path).unwrap();
        let json: serde_json::Value = serde_json::from_str(json_str.trim()).unwrap();
        assert!(
            json.is_array(),
            "Expected JSON array for multi-document stream"
        );
        let arr = json.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0]["foo"], 1);
        assert_eq!(arr[1]["bar"], 2);
        assert_eq!(arr[2]["baz"], 3);
    }

    #[test]
    fn test_yaml_inf_nan_to_json_gives_clear_error() {
        for yaml in &["val: .inf", "val: -.inf", "val: .nan"] {
            let input = InputSource {
                content: (*yaml).to_string(),
                origin: InputOrigin::Stdin,
            };
            let output = OutputWriter::stdout();
            let cmd = ConvertCommand::new(
                ConvertFormat::Json,
                JsonOutput::Compact,
                ParseLimits::default(),
            );
            let err = cmd.execute(&input, &output).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("cannot be represented in JSON"),
                "expected descriptive error, got: {msg}"
            );
        }
    }

    #[test]
    fn test_json_float_preserves_type() {
        let input = InputSource {
            content: r#"{"whole_float": 1.0, "sci": 1.23e10, "integer": 42}"#.to_string(),
            origin: InputOrigin::Stdin,
        };
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.yaml");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));
        let cmd = ConvertCommand::new(
            ConvertFormat::Yaml,
            JsonOutput::Compact,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_ok());

        let yaml_str = std::fs::read_to_string(&temp_path).unwrap();
        // 1.0 must not become bare integer "1"
        assert!(
            yaml_str.contains("whole_float: 1.0"),
            "expected 'whole_float: 1.0' in: {yaml_str}"
        );
        // integer stays integer
        assert!(
            yaml_str.contains("integer: 42"),
            "expected 'integer: 42' in: {yaml_str}"
        );
    }

    #[test]
    fn test_explicit_int_tag_float_to_json() {
        let input = InputSource {
            content: "val: !!int 3.14".to_string(),
            origin: InputOrigin::Stdin,
        };
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().join("output.json");
        let output = OutputWriter::new(OutputTarget::File(temp_path.clone()));
        let cmd = ConvertCommand::new(
            ConvertFormat::Json,
            JsonOutput::Compact,
            ParseLimits::default(),
        );
        assert!(cmd.execute(&input, &output).is_ok());
        let json_str = std::fs::read_to_string(&temp_path).unwrap();
        let json: serde_json::Value = serde_json::from_str(json_str.trim()).unwrap();
        assert_eq!(json["val"], 3, "!!int 3.14 should truncate to integer 3");
    }
}
