//! SARIF 2.1.0 report for code scanning and IDE integration.
//!
//! Rules carry only their `id`; consumers that need descriptions resolve them by code.

use std::collections::BTreeSet;
use std::io;

use serde::Serialize;

use crate::{Diagnostic, Severity};

use super::report::{FileReport, ReportSource};

const SCHEMA: &str =
    "https://docs.oasis-open.org/sarif/sarif/v2.1.0/errata01/os/schemas/sarif-schema-2.1.0.json";

#[derive(Serialize)]
struct Tool<'a> {
    driver: Driver<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Driver<'a> {
    name: &'static str,
    information_uri: &'static str,
    version: &'static str,
    rules: Vec<RuleDescriptor<'a>>,
}

#[derive(Serialize)]
struct RuleDescriptor<'a> {
    id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResult<'a> {
    rule_id: &'a str,
    level: Level,
    message: Message<'a>,
    locations: [Location; 1],
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Level {
    Error,
    Warning,
    Note,
}

impl From<Severity> for Level {
    fn from(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Info | Severity::Hint => Self::Note,
        }
    }
}

#[derive(Serialize)]
struct Message<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    physical_location: PhysicalLocation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhysicalLocation {
    artifact_location: ArtifactLocation,
    region: Region,
}

#[derive(Serialize)]
struct ArtifactLocation {
    uri: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Region {
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
}

impl Region {
    /// Builds the region of `d`, clamping the end to the start so it never precedes it.
    fn of(d: &Diagnostic) -> Self {
        let start = (d.span.start.line(), d.span.start.column());
        let (end_line, end_column) = start.max((d.span.end.line(), d.span.end.column()));
        Self {
            start_line: start.0.get(),
            start_column: start.1.get(),
            end_line: end_line.get(),
            end_column: end_column.get(),
        }
    }
}

fn uri_of(source: &ReportSource) -> String {
    match source {
        ReportSource::Stdin => "stdin".to_owned(),
        ReportSource::File(path) => path.file_uri(),
    }
}

/// Indent of a member of `results` in the pretty layout.
const RESULT_INDENT: &[u8] = b"        ";
/// Indent of the lines of `tool` after its first.
const TOOL_INDENT: &[u8] = b"      ";

/// Writes the pretty JSON of `value` with `indent` before every line after the first, using
/// `buffer` to hold it.
///
/// The JSON of a string holds no line break, so only the layout is indented.
fn write_nested(
    out: &mut impl io::Write,
    value: &impl Serialize,
    indent: &[u8],
    buffer: &mut Vec<u8>,
) -> io::Result<()> {
    buffer.clear();
    serde_json::to_writer_pretty(&mut *buffer, value)?;
    let json = buffer;
    for (index, line) in json.split(|&b| b == b'\n').enumerate() {
        if index > 0 {
            out.write_all(b"\n")?;
            out.write_all(indent)?;
        }
        out.write_all(line)?;
    }
    Ok(())
}

/// What a SARIF log still needs after the results written so far.
///
/// The layout is that of `serde_json::to_string_pretty`. `results` comes before `tool`, so that
/// results are written as they arrive and the rules they name are listed at the end.
#[derive(Debug, Default)]
pub(super) struct Log {
    codes: BTreeSet<String>,
    has_results: bool,
    /// Reused for the JSON of one result at a time.
    buffer: Vec<u8>,
}

impl Log {
    pub(super) fn begin(out: &mut impl io::Write) -> io::Result<Self> {
        write!(
            out,
            "{{\n  \"version\": \"2.1.0\",\n  \"$schema\": \"{SCHEMA}\",\n  \"runs\": [\n    {{\n      \
             \"results\": ["
        )?;
        Ok(Self::default())
    }

    pub(super) fn write_file(
        &mut self,
        out: &mut impl io::Write,
        file: FileReport<'_>,
    ) -> io::Result<()> {
        for d in file.diagnostics {
            if !self.codes.contains(d.code.as_str()) {
                self.codes.insert(d.code.as_str().to_owned());
            }
            out.write_all(if self.has_results { b",\n" } else { b"\n" })?;
            self.has_results = true;
            out.write_all(RESULT_INDENT)?;
            let result = SarifResult {
                rule_id: d.code.as_str(),
                level: d.severity.into(),
                message: Message { text: &d.message },
                locations: [Location {
                    physical_location: PhysicalLocation {
                        artifact_location: ArtifactLocation {
                            uri: uri_of(file.source),
                        },
                        region: Region::of(d),
                    },
                }],
            };
            write_nested(out, &result, RESULT_INDENT, &mut self.buffer)?;
        }
        Ok(())
    }

    pub(super) fn end(&mut self, out: &mut impl io::Write) -> io::Result<()> {
        out.write_all(if self.has_results { b"\n      ]" } else { b"]" })?;
        out.write_all(b",\n      \"tool\": ")?;
        let tool = Tool {
            driver: Driver {
                name: "fast-yaml-linter",
                information_uri: env!("CARGO_PKG_REPOSITORY"),
                version: env!("CARGO_PKG_VERSION"),
                rules: self.codes.iter().map(|id| RuleDescriptor { id }).collect(),
            },
        };
        write_nested(out, &tool, TOOL_INDENT, &mut self.buffer)?;
        out.write_all(b"\n    }\n  ]\n}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formatter::ReportFormat;
    #[cfg(unix)]
    use crate::{DiagnosticBuilder, Location as Loc, Span, config::RuleName};
    #[cfg(unix)]
    use {crate::formatter::ReportPath, std::path::Path};

    #[cfg(unix)]
    fn diagnostic(span: Span) -> Diagnostic {
        DiagnosticBuilder::new(RuleName::LineLength, Severity::Info, "test", span)
            .build_without_excerpt()
    }

    fn render(files: &[FileReport<'_>]) -> String {
        ReportFormat::Sarif.render(files)
    }

    /// The streamed layout against serde's own, with the members in the order they are written.
    #[cfg(unix)]
    #[test]
    fn streamed_layout_is_the_pretty_layout_of_the_whole_log() {
        #[derive(Serialize)]
        struct Whole<'a> {
            version: &'static str,
            #[serde(rename = "$schema")]
            schema: &'static str,
            runs: [Run<'a>; 1],
        }
        #[derive(Serialize)]
        struct Run<'a> {
            results: Vec<serde_json::Value>,
            tool: Tool<'a>,
        }

        let span = Span::new(
            Loc::try_new(1, 1, 0).unwrap(),
            Loc::try_new(1, 2, 1).unwrap(),
        );
        let source = ReportSource::File(ReportPath::from_absolute(Path::new("/w/a.yaml")).unwrap());
        for count in 0..3 {
            let diagnostics = vec![diagnostic(span); count];
            let out = render(&[FileReport {
                source: &source,
                diagnostics: &diagnostics,
            }]);
            let whole: serde_json::Value = serde_json::from_str(&out).unwrap();
            let results: Vec<SarifResult<'_>> = diagnostics
                .iter()
                .map(|d| SarifResult {
                    rule_id: d.code.as_str(),
                    level: d.severity.into(),
                    message: Message { text: &d.message },
                    locations: [Location {
                        physical_location: PhysicalLocation {
                            artifact_location: ArtifactLocation {
                                uri: uri_of(&source),
                            },
                            region: Region::of(d),
                        },
                    }],
                })
                .collect();
            let rules = if count == 0 {
                Vec::new()
            } else {
                vec![RuleDescriptor { id: "line-length" }]
            };
            let log = Whole {
                version: "2.1.0",
                schema: SCHEMA,
                runs: [Run {
                    results: Vec::new(),
                    tool: Tool {
                        driver: Driver {
                            name: "fast-yaml-linter",
                            information_uri: env!("CARGO_PKG_REPOSITORY"),
                            version: env!("CARGO_PKG_VERSION"),
                            rules,
                        },
                    },
                }],
            };
            let tool = serde_json::to_string_pretty(&log.runs[0].tool).unwrap();
            let results = serde_json::to_string_pretty(&results).unwrap();
            let expected = format!(
                "{{\n  \"version\": \"{}\",\n  \"$schema\": \"{}\",\n  \"runs\": [\n    {{\n      \
                 \"results\": {},\n      \"tool\": {}\n    }}\n  ]\n}}\n",
                log.version,
                log.schema,
                results.replace('\n', "\n      "),
                tool.replace('\n', "\n      "),
            );
            assert_eq!(out, expected, "{count}");
            assert_eq!(whole["runs"][0]["results"].as_array().unwrap().len(), count);
        }
    }

    #[test]
    fn empty_run_has_results_array() {
        let out = render(&[]);
        assert!(out.contains("\"version\": \"2.1.0\""));
        assert!(out.contains("\"results\": []"));
    }

    #[cfg(unix)]
    #[test]
    fn result_has_uri_level_and_clamped_region() {
        let inverted = Span::new(
            Loc::try_new(3, 9, 30).unwrap(),
            Loc::try_new(3, 2, 23).unwrap(),
        );
        let source =
            ReportSource::File(ReportPath::from_absolute(Path::new("/w/a b.yaml")).unwrap());
        let diagnostics = [diagnostic(inverted)];
        let out = render(&[FileReport {
            source: &source,
            diagnostics: &diagnostics,
        }]);
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let result = &json["runs"][0]["results"][0];
        assert_eq!(result["ruleId"], "line-length");
        assert_eq!(result["level"], "note");
        let physical = &result["locations"][0]["physicalLocation"];
        assert_eq!(physical["artifactLocation"]["uri"], "file:///w/a%20b.yaml");
        assert_eq!(physical["region"]["endColumn"], 9);
        assert_eq!(
            json["runs"][0]["tool"]["driver"]["rules"][0]["id"],
            "line-length"
        );
    }
}
