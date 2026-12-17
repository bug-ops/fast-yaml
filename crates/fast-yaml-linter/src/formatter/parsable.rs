//! yamllint-style `parsable` report.
//!
//! yamllint knows only `error` and `warning`, so `info` and `hint` diagnostics print as `warning`.

use std::io;

use crate::Severity;

use super::report::{FileReport, ReportSource};

pub(super) fn write_file(out: &mut impl io::Write, file: FileReport<'_>) -> io::Result<()> {
    for d in file.diagnostics {
        match file.source {
            ReportSource::Stdin => write!(out, "stdin"),
            ReportSource::File(path) => write!(out, "{}", flatten(&path.to_string())),
        }?;
        let message = flatten(&d.message);
        writeln!(
            out,
            ":{}:{}: [{}] {} ({})",
            d.span.start.line(),
            d.span.start.column(),
            level(d.severity),
            message,
            d.code.as_str()
        )?;
    }
    Ok(())
}

const fn level(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "error",
        Severity::Warning | Severity::Info | Severity::Hint => "warning",
    }
}

fn flatten(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(files: &[FileReport<'_>]) -> String {
        crate::formatter::ReportFormat::Parsable.render(files)
    }
    use crate::{DiagnosticBuilder, Location, Severity, Span, config::RuleName};

    #[cfg(unix)]
    #[test]
    fn newline_in_path_cannot_start_a_new_line() {
        let span = Span::new(
            Location::try_new(1, 1, 0).unwrap(),
            Location::try_new(1, 2, 1).unwrap(),
        );
        let d = DiagnosticBuilder::new(RuleName::Colons, Severity::Error, "m", span)
            .build_without_excerpt();
        let path = std::path::Path::new("/w/a\n::error::x.yaml");
        let source = ReportSource::File(crate::formatter::ReportPath::from_absolute(path).unwrap());
        let report = FileReport {
            source: &source,
            diagnostics: &[d],
        };
        assert_eq!(render(&[report]).lines().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn control_characters_in_a_path_are_escaped() {
        let span = Span::new(
            Location::try_new(1, 1, 0).unwrap(),
            Location::try_new(1, 2, 1).unwrap(),
        );
        let d = DiagnosticBuilder::new(RuleName::Colons, Severity::Error, "m", span)
            .build_without_excerpt();
        let path = std::path::Path::new("/w/a\u{1b}]0;x\u{7}.yaml");
        let source = ReportSource::File(crate::formatter::ReportPath::from_absolute(path).unwrap());
        let report = FileReport {
            source: &source,
            diagnostics: &[d],
        };
        assert_eq!(
            render(&[report]),
            "/w/a\\u{1b}]0;x\\u{7}.yaml:1:1: [error] m (colons)\n"
        );
    }

    #[test]
    fn info_and_hint_print_as_warning() {
        let span = Span::new(
            Location::try_new(1, 1, 0).unwrap(),
            Location::try_new(1, 2, 1).unwrap(),
        );
        let diagnostics = [Severity::Info, Severity::Hint].map(|s| {
            DiagnosticBuilder::new(RuleName::Colons, s, "m", span).build_without_excerpt()
        });
        let report = FileReport {
            source: &ReportSource::Stdin,
            diagnostics: &diagnostics,
        };
        assert_eq!(
            render(&[report]),
            "stdin:1:1: [warning] m (colons)\nstdin:1:1: [warning] m (colons)\n"
        );
    }

    #[test]
    fn stdin_and_multiline_message() {
        let span = Span::new(
            Location::try_new(2, 3, 5).unwrap(),
            Location::try_new(2, 4, 6).unwrap(),
        );
        let d = DiagnosticBuilder::new(RuleName::Colons, Severity::Error, "a\nb", span)
            .build_without_excerpt();
        let report = FileReport {
            source: &ReportSource::Stdin,
            diagnostics: &[d],
        };
        assert_eq!(render(&[report]), "stdin:2:3: [error] a b (colons)\n");
    }
}
