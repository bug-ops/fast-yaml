//! CI-oriented report formats that name the file each diagnostic belongs to.

use std::fmt::{self, Write as _};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::string::FromUtf8Error;

use fast_yaml_core::fs::DisplayPath;

use crate::Diagnostic;

use super::{WRITE_BUFFER, github, parsable};

/// Error returned when a [`ReportPath`] is built from a relative path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("report path '{}' is not absolute", DisplayPath::new(.0))]
pub struct NotAbsolute(PathBuf);

/// Absolute path of a linted file, as printed by the report formats.
///
/// Reports are consumed from arbitrary working directories, so every format names files by
/// absolute path. Windows verbatim prefixes (`\\?\C:\`, `\\?\UNC\`) produced by canonicalization
/// are stripped so the path matches the one the CI runner exposes. The linter performs no I/O:
/// callers canonicalize before constructing the path.
///
/// # Examples
///
/// ```
/// # #[cfg(unix)]
/// # fn main() -> Result<(), fast_yaml_linter::formatter::NotAbsolute> {
/// use std::path::Path;
/// use fast_yaml_linter::formatter::ReportPath;
///
/// let path = ReportPath::from_absolute(Path::new("/work/a b.yaml"))?;
/// assert_eq!(path.file_uri(), "file:///work/a%20b.yaml");
/// assert!(ReportPath::from_absolute(Path::new("a.yaml")).is_err());
/// # Ok(())
/// # }
/// # #[cfg(not(unix))]
/// # fn main() {}
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportPath(PathBuf);

impl ReportPath {
    /// Wraps an absolute path, stripping a Windows verbatim prefix.
    ///
    /// # Errors
    ///
    /// Returns [`NotAbsolute`] when `path` is relative.
    pub fn from_absolute(path: &Path) -> Result<Self, NotAbsolute> {
        if !path.is_absolute() {
            return Err(NotAbsolute(path.to_path_buf()));
        }
        let stripped = path.to_str().and_then(strip_verbatim);
        Ok(Self(
            stripped.map_or_else(|| path.to_path_buf(), PathBuf::from),
        ))
    }

    /// Returns the path in the platform's native spelling.
    #[must_use]
    pub fn native(&self) -> &Path {
        &self.0
    }

    /// Returns the path as an RFC 3986 `file:` URI.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(unix)]
    /// # fn main() -> Result<(), fast_yaml_linter::formatter::NotAbsolute> {
    /// use std::path::Path;
    /// use fast_yaml_linter::formatter::ReportPath;
    ///
    /// let path = ReportPath::from_absolute(Path::new("/srv/ci/50%#.yaml"))?;
    /// assert_eq!(path.file_uri(), "file:///srv/ci/50%25%23.yaml");
    /// # Ok(())
    /// # }
    /// # #[cfg(not(unix))]
    /// # fn main() {}
    /// ```
    #[must_use]
    pub fn file_uri(&self) -> String {
        file_uri_of(self.0.as_os_str().as_encoded_bytes())
    }
}

impl fmt::Display for ReportPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        DisplayPath::new(&self.0).fmt(f)
    }
}

fn strip_verbatim(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(unc) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{unc}"));
    }
    is_drive_path(rest.as_bytes()).then(|| rest.to_owned())
}

const fn is_drive_path(bytes: &[u8]) -> bool {
    matches!(bytes, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// A leading `//` is a UNC path only on Windows; on Unix it is an ordinary absolute path.
const fn is_unc_path(bytes: &[u8]) -> bool {
    matches!(bytes, [b'\\', b'\\', ..]) || (cfg!(windows) && matches!(bytes, [b'/', b'/', ..]))
}

fn file_uri_of(path: &[u8]) -> String {
    let unc = is_unc_path(path);
    let windows_style = unc || is_drive_path(path);
    let normalized: Vec<u8> = path
        .iter()
        .map(|&b| if windows_style && b == b'\\' { b'/' } else { b })
        .collect();
    let mut uri = String::from("file://");
    if let (true, Some(host_and_path)) = (unc, normalized.get(2..)) {
        percent_encode_into(&mut uri, host_and_path);
    } else {
        if is_drive_path(&normalized) {
            uri.push('/');
        }
        percent_encode_into(&mut uri, &normalized);
    }
    uri
}

fn percent_encode_into(out: &mut String, bytes: &[u8]) {
    for &b in bytes {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
            );
        if keep {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

/// Where the diagnostics of one report entry were found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportSource {
    /// Standard input, which has no path.
    Stdin,
    /// A file on disk.
    File(ReportPath),
}

/// Diagnostics of one input, ready to be rendered by a [`ReportFormat`].
#[derive(Debug, Clone, Copy)]
pub struct FileReport<'a> {
    /// The input the diagnostics belong to.
    pub source: &'a ReportSource,
    /// Diagnostics found in that input.
    pub diagnostics: &'a [Diagnostic],
}

/// Machine-readable report format for CI systems.
///
/// # Examples
///
/// ```
/// # #[cfg(unix)]
/// # fn main() -> Result<(), fast_yaml_linter::formatter::NotAbsolute> {
/// use std::path::Path;
/// use fast_yaml_linter::formatter::{FileReport, ReportFormat, ReportPath, ReportSource};
/// use fast_yaml_linter::config::RuleName;
/// use fast_yaml_linter::{DiagnosticBuilder, DiagnosticCode, Location, Severity, Span};
///
/// let span = Span::new(Location::try_new(3, 5, 20).unwrap(), Location::try_new(3, 9, 24).unwrap());
/// let diagnostic =
///     DiagnosticBuilder::new(RuleName::Truthy, Severity::Warning, "truthy value", span)
///         .build_without_excerpt();
/// let source = ReportSource::File(ReportPath::from_absolute(Path::new("/w/a.yaml"))?);
/// let report = FileReport { source: &source, diagnostics: &[diagnostic] };
///
/// let out = ReportFormat::Parsable.render(&[report]);
/// assert_eq!(out, "/w/a.yaml:3:5: [warning] truthy value (truthy)\n");
/// # Ok(())
/// # }
/// # #[cfg(not(unix))]
/// # fn main() {}
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReportFormat {
    /// GitHub Actions workflow commands (`::error file=...::message`).
    Github,
    /// One `path:line:col: [level] message (code)` line per diagnostic, as yamllint prints.
    Parsable,
    /// SARIF 2.1.0 JSON log.
    #[cfg(feature = "sarif-output")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sarif-output")))]
    Sarif,
}

impl ReportFormat {
    /// Renders `files` in this format.
    ///
    /// The SARIF report is never empty; the line-based formats render an
    /// empty string when there is nothing to report.
    #[must_use]
    pub fn render(self, files: &[FileReport<'_>]) -> String {
        let rendered = self.writer(Vec::new()).and_then(|mut writer| {
            files.iter().try_for_each(|file| writer.write_file(*file))?;
            writer.finish()
        });
        // A `Vec` never fails to take bytes and formatters write only UTF-8 text
        String::from_utf8(rendered.unwrap_or_default())
            .unwrap_or_else(FromUtf8Error::into_utf8_lossy)
    }

    /// Starts a report that is written to `out` one file at a time.
    ///
    /// Writing the files one by one and then calling [`ReportWriter::finish`] gives the same
    /// bytes as [`ReportFormat::render`] of all of them. Files are listed in the order they are
    /// written. Output is buffered, so an error of `out` may surface only at a later call.
    ///
    /// # Errors
    ///
    /// Returns the error of `out`.
    ///
    /// # Examples
    ///
    /// ```
    /// use fast_yaml_linter::Linter;
    /// use fast_yaml_linter::formatter::{FileReport, ReportFormat, ReportSource};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let diagnostics = Linter::default().lint("a: 1\na: 2\n")?;
    /// let mut writer = ReportFormat::Parsable.writer(Vec::new())?;
    /// writer.write_file(FileReport { source: &ReportSource::Stdin, diagnostics: &diagnostics })?;
    /// assert!(writer.finish()?.starts_with(b"stdin:2:"));
    /// # Ok(())
    /// # }
    /// ```
    pub fn writer<W: io::Write>(self, out: W) -> io::Result<ReportWriter<W>> {
        let out = BufWriter::with_capacity(WRITE_BUFFER, out);
        let (layout, out) = match self {
            Self::Github => (Layout::Github, out),
            Self::Parsable => (Layout::Parsable, out),
            #[cfg(feature = "sarif-output")]
            Self::Sarif => {
                let mut out = out;
                (Layout::Sarif(super::sarif::Log::begin(&mut out)?), out)
            }
        };
        Ok(ReportWriter { out, layout })
    }
}

/// What a report writer of one format keeps between files.
#[derive(Debug)]
enum Layout {
    Github,
    Parsable,
    #[cfg(feature = "sarif-output")]
    Sarif(super::sarif::Log),
}

/// A report being streamed to a writer, created by [`ReportFormat::writer`].
///
/// Only [`ReportWriter::finish`] completes the report; dropping it earlier leaves a truncated
/// document.
#[derive(Debug)]
pub struct ReportWriter<W: io::Write> {
    out: BufWriter<W>,
    layout: Layout,
}

impl<W: io::Write> ReportWriter<W> {
    /// Appends the diagnostics of one input.
    ///
    /// # Errors
    ///
    /// Returns the error of the underlying writer.
    pub fn write_file(&mut self, file: FileReport<'_>) -> io::Result<()> {
        match &mut self.layout {
            Layout::Github => github::write_file(&mut self.out, file),
            Layout::Parsable => parsable::write_file(&mut self.out, file),
            #[cfg(feature = "sarif-output")]
            Layout::Sarif(log) => log.write_file(&mut self.out, file),
        }
    }

    /// Completes the report, flushes it and returns the underlying writer.
    ///
    /// # Errors
    ///
    /// Returns the error of the underlying writer.
    pub fn finish(mut self) -> io::Result<W> {
        match &mut self.layout {
            Layout::Github | Layout::Parsable => {}
            #[cfg(feature = "sarif-output")]
            Layout::Sarif(log) => log.end(&mut self.out)?,
        }
        self.out.flush()?;
        self.out
            .into_inner()
            .map_err(io::IntoInnerError::into_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri(path: &str) -> String {
        file_uri_of(path.as_bytes())
    }

    #[test]
    fn unix_paths() {
        assert_eq!(uri("/a/b.yaml"), "file:///a/b.yaml");
        assert_eq!(
            uri("/a b/c#d?e[f]%.yaml"),
            "file:///a%20b/c%23d%3Fe%5Bf%5D%25.yaml"
        );
        assert_eq!(uri("/tmp/\u{e9}.yaml"), "file:///tmp/%C3%A9.yaml");
        assert_eq!(uri("/a/b\\c"), "file:///a/b%5Cc");
        assert_eq!(uri("/a\nb"), "file:///a%0Ab");
    }

    #[test]
    fn windows_drive_paths() {
        assert_eq!(uri(r"C:\a b\c.yaml"), "file:///C:/a%20b/c.yaml");
        assert_eq!(uri("D:/x/y.yaml"), "file:///D:/x/y.yaml");
    }

    #[test]
    fn windows_unc_paths() {
        assert_eq!(uri(r"\\srv\share\a.yaml"), "file://srv/share/a.yaml");
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_double_slash_is_not_unc() {
        assert_eq!(uri("//srv/a.yaml"), "file:////srv/a.yaml");
    }

    #[test]
    fn verbatim_prefixes_are_stripped() {
        assert_eq!(
            strip_verbatim(r"\\?\C:\a\b.yaml"),
            Some(r"C:\a\b.yaml".to_owned())
        );
        assert_eq!(
            strip_verbatim(r"\\?\UNC\srv\share\a"),
            Some(r"\\srv\share\a".to_owned())
        );
        assert_eq!(strip_verbatim(r"C:\a"), None);
        assert_eq!(strip_verbatim(r"\\?\Volume{1}\a"), None);
    }

    #[test]
    fn relative_path_is_rejected() {
        assert!(ReportPath::from_absolute(Path::new("a/b.yaml")).is_err());
    }
}
