//! Acceptance tests of the streaming report writer (#853).

#![cfg(feature = "sarif-output")]

use std::io::{self, Write};
use std::path::Path;

use fast_yaml_linter::formatter::{FileReport, ReportFormat, ReportPath, ReportSource};
use fast_yaml_linter::{Diagnostic, Linter};

const FORMATS: [ReportFormat; 3] = [
    ReportFormat::Github,
    ReportFormat::Parsable,
    ReportFormat::Sarif,
];

fn source(name: &str) -> ReportSource {
    let root = if cfg!(windows) { r"C:\work" } else { "/work" };
    ReportSource::File(ReportPath::from_absolute(&Path::new(root).join(name)).unwrap())
}

fn lint(text: &str) -> Vec<Diagnostic> {
    Linter::default().lint(text).unwrap()
}

fn written(format: ReportFormat, files: &[FileReport<'_>]) -> String {
    let mut writer = format.writer(Vec::new()).unwrap();
    for file in files {
        writer.write_file(*file).unwrap();
    }
    String::from_utf8(writer.finish().unwrap()).unwrap()
}

#[test]
fn writing_file_by_file_equals_rendering_all_at_once() {
    let first = lint("key: 1\nkey: 2\n");
    let second = lint("a: yes   \nb:  2\n");
    assert!(!first.is_empty() && !second.is_empty());
    let sources = [source("a.yaml"), source("b.yaml"), source("c.yaml")];
    let all = [
        FileReport {
            source: &sources[0],
            diagnostics: &first,
        },
        FileReport {
            source: &sources[1],
            diagnostics: &[],
        },
        FileReport {
            source: &sources[2],
            diagnostics: &second,
        },
    ];
    for format in FORMATS {
        for count in 0..=all.len() {
            let files = &all[..count];
            assert_eq!(
                written(format, files),
                format.render(files),
                "{format:?} with {count} files"
            );
        }
    }
}

#[test]
fn sarif_lists_results_before_the_tool_and_sorts_the_rules() {
    let diagnostics = lint("b: yes   \nb:  2\n");
    let name = source("a.yaml");
    let out = written(
        ReportFormat::Sarif,
        &[FileReport {
            source: &name,
            diagnostics: &diagnostics,
        }],
    );
    let results = out.find("\"results\"").expect("results");
    let tool = out.find("\"tool\"").expect("tool");
    assert!(results < tool, "{out}");
    assert!(out.ends_with("}\n"), "{out}");

    let log: serde_json::Value = serde_json::from_str(&out).unwrap();
    let ids: Vec<&str> = log["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule["id"].as_str().unwrap())
        .collect();
    let mut expected: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
    expected.sort_unstable();
    expected.dedup();
    assert_eq!(ids, expected);

    let empty: serde_json::Value =
        serde_json::from_str(&written(ReportFormat::Sarif, &[])).unwrap();
    assert_eq!(empty["runs"][0]["results"], serde_json::json!([]));
}

/// Fails every write once `left` bytes have been taken.
struct Full {
    left: usize,
}

impl Write for Full {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.left = self
            .left
            .checked_sub(buf.len())
            .ok_or_else(|| io::Error::other("disk full"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_write_error_reaches_the_caller_while_files_are_still_being_added() {
    let diagnostics = lint("key: 1\nkey: 2\n");
    let name = source("a.yaml");
    let report = FileReport {
        source: &name,
        diagnostics: &diagnostics,
    };
    for format in FORMATS {
        // A writer that holds the whole report back would accept every file
        let failed = format
            .writer(Full { left: 1024 })
            .and_then(|mut writer| (0..10_000).try_for_each(|_| writer.write_file(report)));
        assert_eq!(failed.unwrap_err().to_string(), "disk full", "{format:?}");
    }
}
