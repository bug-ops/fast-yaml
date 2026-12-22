use std::io;

use fast_yaml_core::Parser;
use fast_yaml_core::limits::ParseLimits;

use crate::config::CommonConfig;
use crate::error::{Doing, Result, WhileDoing as _};
use crate::io::InputSource;
use crate::reporter::{ReportEvent, Reporter};

/// Whether `fy parse` reports key and depth statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stats {
    /// Report them.
    Show,
    /// Report only that the YAML is valid.
    Hide,
}

/// Parse command implementation
pub struct ParseCommand {
    stats: Stats,
    config: CommonConfig,
    limits: ParseLimits,
}

impl ParseCommand {
    pub const fn new(config: CommonConfig, stats: Stats, limits: ParseLimits) -> Self {
        Self {
            stats,
            config,
            limits,
        }
    }

    /// Execute parse command
    pub fn execute(&self, input: &InputSource) -> Result<()> {
        let mut reporter = Reporter::new(self.config.output.clone());
        reporter.start_timing();

        let documents = Parser::parse_all_with_limits(input.as_str(), &self.limits)
            .doing(|| Doing::ParseYaml)?;

        reporter.report(ReportEvent::Success {
            message: "YAML is valid",
        })?;

        if self.stats == Stats::Show && !documents.is_empty() {
            print_statistics(&documents, &reporter)?;
        }

        if let Some(duration) = reporter.elapsed() {
            reporter.report(ReportEvent::Timing {
                operation: "parse",
                duration,
            })?;
        }

        Ok(())
    }
}

/// Reports the key count and nesting depth over every document of the stream.
fn print_statistics(documents: &[fast_yaml_core::Value], reporter: &Reporter) -> io::Result<()> {
    let (keys, max_depth) = documents
        .iter()
        .map(|document| count_keys_and_depth(document, 0))
        .fold((0, 0), combine);
    reporter.report(ReportEvent::Statistics { keys, max_depth })
}

/// Adds the key counts and keeps the larger depth.
fn combine((keys, depth): (usize, usize), (more, deeper): (usize, usize)) -> (usize, usize) {
    (keys + more, depth.max(deeper))
}

/// Recursively count keys and max depth, in mapping keys and set members as well as values.
fn count_keys_and_depth(value: &fast_yaml_core::Value, current_depth: usize) -> (usize, usize) {
    use fast_yaml_core::Value;

    let child_depth = current_depth + 1;
    let child = |node| count_keys_and_depth(node, child_depth);
    match value {
        Value::Mapping(map) => map
            .iter()
            .flat_map(|(key, value)| [child(key), child(value)])
            .fold((map.len(), child_depth), combine),
        Value::Sequence(items) => items.iter().map(child).fold((0, child_depth), combine),
        Value::Set(set) => set
            .iter()
            .map(child)
            .fold((set.len(), child_depth), combine),
        _ => (0, current_depth),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::input::InputOrigin;

    #[test]
    fn test_parse_valid_yaml() {
        let input = InputSource {
            content: "name: test\nvalue: 123".to_string(),
            origin: InputOrigin::Stdin,
        };

        let config = CommonConfig::new().with_output(
            crate::config::OutputConfig::new().with_verbosity(crate::config::Verbosity::Quiet),
        );
        let cmd = ParseCommand::new(config, Stats::Hide, ParseLimits::default());
        assert!(cmd.execute(&input).is_ok());
    }

    #[test]
    fn test_parse_invalid_yaml() {
        let input = InputSource {
            content: "invalid: [".to_string(),
            origin: InputOrigin::Stdin,
        };

        let config = CommonConfig::new().with_output(
            crate::config::OutputConfig::new().with_verbosity(crate::config::Verbosity::Quiet),
        );
        let cmd = ParseCommand::new(config, Stats::Hide, ParseLimits::default());
        assert!(cmd.execute(&input).is_err());
    }

    #[test]
    fn test_parse_empty_yaml() {
        let input = InputSource {
            content: String::new(),
            origin: InputOrigin::Stdin,
        };

        let config = CommonConfig::new().with_output(
            crate::config::OutputConfig::new().with_verbosity(crate::config::Verbosity::Quiet),
        );
        let cmd = ParseCommand::new(config, Stats::Hide, ParseLimits::default());
        assert!(cmd.execute(&input).is_ok());
    }

    #[test]
    fn test_parse_null_document() {
        let input = InputSource {
            content: "~".to_string(),
            origin: InputOrigin::Stdin,
        };

        let config = CommonConfig::new().with_output(
            crate::config::OutputConfig::new().with_verbosity(crate::config::Verbosity::Quiet),
        );
        let cmd = ParseCommand::new(config, Stats::Hide, ParseLimits::default());
        assert!(cmd.execute(&input).is_ok());
    }

    #[test]
    fn test_parse_comment_only_document() {
        let input = InputSource {
            content: "# just a comment\n".to_string(),
            origin: InputOrigin::Stdin,
        };

        let config = CommonConfig::new().with_output(
            crate::config::OutputConfig::new().with_verbosity(crate::config::Verbosity::Quiet),
        );
        let cmd = ParseCommand::new(config, Stats::Hide, ParseLimits::default());
        assert!(cmd.execute(&input).is_ok());
    }

    #[test]
    fn test_count_keys_and_depth_simple() {
        let yaml = "name: test\nvalue: 123";
        let value = Parser::parse_str(yaml).unwrap().unwrap();

        let (keys, depth) = count_keys_and_depth(&value, 0);
        assert_eq!(keys, 2);
        assert_eq!(depth, 1);
    }

    #[test]
    fn test_count_keys_and_depth_nested() {
        let yaml = "parent:\n  child1: value1\n  child2: value2";
        let value = Parser::parse_str(yaml).unwrap().unwrap();

        let (keys, depth) = count_keys_and_depth(&value, 0);
        assert_eq!(keys, 3); // parent, child1, child2
        assert!(depth >= 2);
    }

    #[test]
    fn test_count_keys_and_depth_of_complex_keys() {
        let block = Parser::parse_str("? {a: {b: 1}}\n: value\n")
            .unwrap()
            .unwrap();
        assert_eq!(count_keys_and_depth(&block, 0), (3, 3));
        let set = Parser::parse_str("!!set {? {a: 1}}\n").unwrap().unwrap();
        assert_eq!(count_keys_and_depth(&set, 0), (2, 2));
    }
}
