//! `fy lsp`: a language server over stdio that publishes lint diagnostics.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use fast_yaml_core::NormalizedInput;
use fast_yaml_linter::config::CanonicalPath;
use fast_yaml_linter::formatter::{input_error_diagnostic, syntax_diagnostic};
use fast_yaml_linter::{Diagnostic, LintConfig, LintSource, Linter, SchemaFile, Severity};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, Exit, Notification as _,
    PublishDiagnostics,
};
use lsp_types::request::{Request as _, Shutdown};
use lsp_types::{
    DiagnosticSeverity, DidChangeTextDocumentParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, NumberOrString, Position, PublishDiagnosticsParams, Range,
    ServerCapabilities, ServerInfo, TextDocumentSyncCapability, TextDocumentSyncKind, Uri,
};
use serde::de::DeserializeOwned;

use crate::commands::lint::LintCommand;
use crate::error::ExitCode;
use crate::file_filter::FileFilter;

/// How long the server waits for another message before it lints what it has.
const DRAIN_WAIT: Duration = Duration::from_millis(10);

/// Most messages handled before the diagnostics are published, however fast they arrive.
const MAX_BATCH: usize = 256;

/// The size and modification time of a schema file.
type Stamp = Option<(u64, SystemTime)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// The configured schema and the state of its file when it was last loaded.
struct WatchedSchema {
    file: SchemaFile,
    stamp: Stamp,
    /// Why the current file cannot be used.
    error: Option<String>,
}

struct OpenDocument {
    text: String,
    version: i32,
}

/// The lint settings and the documents the client has open.
struct Workspace {
    /// Settings of `file:` documents: the config file found from the working directory.
    configured: LintConfig,
    file_filter: FileFilter,
    /// Settings of every other document: no config file.
    plain: LintConfig,
    schema: Option<WatchedSchema>,
    open: BTreeMap<String, OpenDocument>,
    /// Documents to publish for, open or just closed.
    dirty: BTreeMap<String, Uri>,
}

impl Workspace {
    /// Reloads the schema if its file changed.
    fn refresh_schema(&mut self) {
        let Some(schema) = &mut self.schema else {
            return;
        };
        let current = stamp(schema.file.path());
        if current == schema.stamp {
            return;
        }
        schema.stamp = current;
        match schema.file.load() {
            Ok(loaded) => {
                schema.error = None;
                self.configured = self.configured.clone().with_schema(Arc::new(loaded));
            }
            Err(err) => schema.error = Some(err.to_string()),
        }
    }

    fn diagnostics(&self, uri: &Uri, text: &str) -> Vec<lsp_types::Diagnostic> {
        let file = file_path(uri.as_str());
        let config = if file.is_some() {
            &self.configured
        } else {
            &self.plain
        };
        // A buffer never saved has no canonical path and no per-path settings
        let resolved = file.as_deref().and_then(|path| path.canonicalize().ok());
        if resolved
            .as_deref()
            .is_some_and(|path| self.file_filter.is_ignored(path, false))
        {
            return Vec::new();
        }
        let canonical = resolved.and_then(|path| CanonicalPath::new(&path).ok());
        let at_start = |message: String| {
            vec![convert(
                &input_error_diagnostic(message),
                &Positions::new(""),
                None,
            )]
        };
        if let Err(err) = config.max_input_bytes.check(text.len()) {
            return at_start(err.to_string());
        }
        if file.is_some()
            && let Some(error) = self.schema.as_ref().and_then(|schema| schema.error.clone())
        {
            return at_start(error);
        }
        let linter = Linter::with_config(config.clone());
        let found = LintSource::new(text).and_then(|source| {
            canonical.as_ref().map_or_else(
                || linter.lint_source(&source),
                |path| linter.lint_source_file(&source, path),
            )
        });
        let found = found.unwrap_or_else(|err| vec![syntax_diagnostic(&err, text)]);
        let input = NormalizedInput::new(text).ok();
        let positions = Positions::new(text);
        found
            .iter()
            .map(|diagnostic| convert(diagnostic, &positions, input.as_ref()))
            .collect()
    }

    /// Lints the open documents that changed and empties the closed ones.
    fn publish(&mut self, connection: &Connection) -> Result<()> {
        if self.dirty.is_empty() {
            return Ok(());
        }
        self.refresh_schema();
        for (key, uri) in std::mem::take(&mut self.dirty) {
            let document = self.open.get(&key);
            let params = PublishDiagnosticsParams {
                diagnostics: document
                    .map_or_else(Vec::new, |d| isolated(|| self.diagnostics(&uri, &d.text))),
                version: document.map(|d| d.version),
                uri,
            };
            send(
                connection,
                Notification::new(PublishDiagnostics::METHOD.to_owned(), params),
            )?;
        }
        Ok(())
    }

    fn notify(&mut self, notification: Notification) {
        match notification.method.as_str() {
            DidOpenTextDocument::METHOD => {
                if let Some(params) = params::<DidOpenTextDocumentParams>(notification) {
                    let document = params.text_document;
                    let key = document.uri.as_str().to_owned();
                    self.open.insert(
                        key.clone(),
                        OpenDocument {
                            text: document.text,
                            version: document.version,
                        },
                    );
                    self.dirty.insert(key, document.uri);
                }
            }
            DidChangeTextDocument::METHOD => {
                if let Some(mut params) = params::<DidChangeTextDocumentParams>(notification) {
                    let key = params.text_document.uri.as_str().to_owned();
                    // Full sync: the last change is the whole text
                    if let Some(document) = self.open.get_mut(&key)
                        && let Some(change) = params.content_changes.pop()
                    {
                        document.text = change.text;
                        document.version = params.text_document.version;
                        self.dirty.insert(key, params.text_document.uri);
                    }
                }
            }
            DidCloseTextDocument::METHOD => {
                if let Some(params) = params::<DidCloseTextDocumentParams>(notification) {
                    let key = params.text_document.uri.as_str().to_owned();
                    if self.open.remove(&key).is_some() {
                        self.dirty.insert(key, params.text_document.uri);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Runs one lint so that a panic in it costs that document's diagnostics, not the server.
fn isolated(lint: impl FnOnce() -> Vec<lsp_types::Diagnostic>) -> Vec<lsp_types::Diagnostic> {
    // Nothing is shared mutably with the lint, so no state can be left half changed
    catch_unwind(AssertUnwindSafe(lint)).unwrap_or_else(|_| {
        let failed = input_error_diagnostic("the linter failed on this document");
        vec![convert(&failed, &Positions::new(""), None)]
    })
}

fn params<T: DeserializeOwned>(notification: Notification) -> Option<T> {
    serde_json::from_value(notification.params)
        .inspect_err(|err| tracing::warn!("invalid {}: {err}", notification.method))
        .ok()
}

fn send(connection: &Connection, message: impl Into<Message>) -> Result<()> {
    connection
        .sender
        .send(message.into())
        .context("the client is gone")
}

fn refuse(connection: &Connection, id: RequestId, code: ErrorCode, text: &str) -> Result<()> {
    send(
        connection,
        Response::new_err(id, code as i32, text.to_owned()),
    )
}

/// The path a `file:` URI of this machine names.
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let start = rest.find('/')?;
    let (authority, path) = rest.split_at_checked(start)?;
    if !matches!(authority, "" | "localhost") {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let escaped = (byte == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(decoded) = escaped {
            bytes.push(decoded);
            rest = tail.get(2..).unwrap_or_default();
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    native_path(bytes)
}

#[cfg(unix)]
#[expect(clippy::unnecessary_wraps, reason = "fails on other platforms")]
fn native_path(bytes: Vec<u8>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(not(unix))]
fn native_path(bytes: Vec<u8>) -> Option<PathBuf> {
    let path = String::from_utf8(bytes).ok()?;
    // `/C:/dir` names the drive path `C:/dir`
    let drive = path
        .strip_prefix('/')
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    Some(PathBuf::from(drive.unwrap_or(&path)))
}

/// Most bytes scanned for one position.
const CHECKPOINT_BYTES: usize = 512;

/// The LSP position at a byte offset.
#[derive(Clone, Copy)]
struct Checkpoint {
    offset: usize,
    line: u32,
    column: u32,
}

/// LSP positions of a text: lines end at `\n`, `\r\n` or `\r`, and columns count UTF-16 code
/// units, a byte order mark included.
///
/// Positions are recorded every few bytes, so that neither many diagnostics nor a long line
/// makes a lookup scan from far away.
struct Positions<'a> {
    text: &'a str,
    checkpoints: Vec<Checkpoint>,
}

impl<'a> Positions<'a> {
    fn new(text: &'a str) -> Self {
        let mut at = Checkpoint {
            offset: 0,
            line: 0,
            column: 0,
        };
        let mut checkpoints = vec![at];
        let mut chars = text.chars().peekable();
        let mut recorded = 0;
        while let Some(c) = chars.next() {
            at = step(at, c, chars.peek().copied());
            if at.offset - recorded >= CHECKPOINT_BYTES {
                recorded = at.offset;
                checkpoints.push(at);
            }
        }
        Self { text, checkpoints }
    }

    fn position(&self, offset: usize) -> Position {
        let offset = self.text.floor_char_boundary(offset);
        let index = self.checkpoints.partition_point(|c| c.offset <= offset);
        let Some(mut at) = self.checkpoints.get(index.saturating_sub(1)).copied() else {
            return Position::default();
        };
        let mut chars = self
            .text
            .get(at.offset..)
            .unwrap_or_default()
            .chars()
            .peekable();
        while at.offset < offset
            && let Some(c) = chars.next()
        {
            at = step(at, c, chars.peek().copied());
        }
        Position::new(at.line, at.column)
    }
}

/// The position after `c`, which `next` follows.
fn step(at: Checkpoint, c: char, next: Option<char>) -> Checkpoint {
    let ends_line = c == '\n' || (c == '\r' && next != Some('\n'));
    Checkpoint {
        offset: at.offset + c.len_utf8(),
        line: at.line.saturating_add(u32::from(ends_line)),
        column: if ends_line {
            0
        } else {
            // A `char` is one or two units
            at.column
                .saturating_add(if c.len_utf16() == 1 { 1 } else { 2 })
        },
    }
}

fn convert(
    diagnostic: &Diagnostic,
    positions: &Positions<'_>,
    input: Option<&NormalizedInput<'_>>,
) -> lsp_types::Diagnostic {
    let at =
        |offset| positions.position(input.map_or(offset, |input| input.original_offset(offset)));
    lsp_types::Diagnostic {
        range: Range::new(
            at(diagnostic.span.start.offset()),
            at(diagnostic.span.end.offset()),
        ),
        severity: Some(match diagnostic.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
            Severity::Info => DiagnosticSeverity::INFORMATION,
            _ => DiagnosticSeverity::HINT,
        }),
        code: Some(NumberOrString::String(diagnostic.code.as_str().to_owned())),
        source: Some("fy".to_owned()),
        message: diagnostic.message.clone().into_owned(),
        ..lsp_types::Diagnostic::default()
    }
}

/// How the session ended.
enum Session {
    /// `exit` after `shutdown`.
    Clean,
    /// `exit` without `shutdown`, or the input closed.
    Aborted,
}

fn serve(connection: &Connection, workspace: &mut Workspace) -> Result<Session> {
    let capabilities = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Kind(TextDocumentSyncKind::FULL)),
        ..ServerCapabilities::default()
    };
    let server_info = ServerInfo {
        name: "fy".to_owned(),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
    };
    let (id, _) = connection.initialize_start()?;
    connection.initialize_finish(
        id,
        serde_json::json!({ "capabilities": capabilities, "serverInfo": server_info }),
    )?;

    let mut shutting_down = false;
    while let Ok(first) = connection.receiver.recv() {
        let mut next = Some(first);
        let mut handled = 0;
        while let Some(message) = next {
            match message {
                Message::Request(Request { id, method, .. }) => {
                    // What the client sent before the request is published before the answer
                    workspace.publish(connection)?;
                    if shutting_down {
                        refuse(connection, id, ErrorCode::InvalidRequest, "shutting down")?;
                    } else if method == Shutdown::METHOD {
                        shutting_down = true;
                        send(connection, Response::new_ok(id, ()))?;
                    } else {
                        refuse(connection, id, ErrorCode::MethodNotFound, "unsupported")?;
                    }
                }
                Message::Notification(notification) if notification.method == Exit::METHOD => {
                    return Ok(if shutting_down {
                        Session::Clean
                    } else {
                        Session::Aborted
                    });
                }
                Message::Notification(notification) => workspace.notify(notification),
                Message::Response(_) => {}
            }
            handled += 1;
            next = (handled < MAX_BATCH)
                .then(|| connection.receiver.recv_timeout(DRAIN_WAIT).ok())
                .flatten();
        }
        workspace.publish(connection)?;
    }
    Ok(Session::Aborted)
}

/// Serves one client on stdin and stdout until it sends `exit` or closes the input.
///
/// `file:` documents are linted with the settings of `cmd`, others with `plain`.
///
/// # Errors
///
/// Returns an error if the protocol is broken or the streams fail.
pub fn run(cmd: LintCommand, plain: LintConfig) -> Result<ExitCode> {
    let schema = cmd.schema_file.map(|file| WatchedSchema {
        stamp: stamp(file.path()),
        file,
        error: None,
    });
    let mut workspace = Workspace {
        configured: cmd.lint_config,
        file_filter: cmd.file_filter,
        plain,
        schema,
        open: BTreeMap::new(),
        dirty: BTreeMap::new(),
    };
    let (connection, threads) = Connection::stdio();
    let session = serve(&connection, &mut workspace);
    // Closing the sender lets the writer thread finish
    drop(connection);
    match session? {
        Session::Clean => {
            threads
                .join()
                .context("the language server streams failed")?;
            Ok(ExitCode::Success)
        }
        // The reader may still wait for input, so it is not joined
        Session::Aborted => Ok(ExitCode::Failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_lint_is_one_diagnostic() {
        let found = isolated(|| std::panic::panic_any("boom"));
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn positions_count_utf16_units_and_every_line_ending() {
        let text = "\u{FEFF}a\r\nb\rc\n\u{1F600}d";
        let positions = Positions::new(text);
        let at = |needle| positions.position(text.find(needle).unwrap());
        assert_eq!(positions.position(3), Position::new(0, 1));
        assert_eq!(at('b'), Position::new(1, 0));
        assert_eq!(at('c'), Position::new(2, 0));
        assert_eq!(at('d'), Position::new(3, 2));
        assert_eq!(positions.position(1000), Position::new(3, 3));
    }

    #[test]
    fn many_positions_of_a_long_line_do_not_rescan_it() {
        let text = format!("{}\nz", "\u{1F600}".repeat(1 << 20));
        let positions = Positions::new(&text);
        for i in 0..20_000 {
            let found = positions.position(4 * (i * 50));
            assert_eq!(found, Position::new(0, u32::try_from(i * 100).unwrap()));
        }
        assert_eq!(positions.position(text.len() - 1), Position::new(1, 0));
    }

    #[cfg(unix)]
    #[test]
    fn only_local_file_uris_have_a_path() {
        assert_eq!(
            file_path("file:///a%20b/c.yaml"),
            Some(PathBuf::from("/a b/c.yaml"))
        );
        assert_eq!(
            file_path("file://localhost/x%2"),
            Some(PathBuf::from("/x%2"))
        );
        assert_eq!(file_path("file://host/x"), None);
        assert_eq!(file_path("untitled:Untitled-1"), None);
    }

    fn notification(method: &str, params: serde_json::Value) -> Message {
        Notification::new(method.to_owned(), params).into()
    }

    fn open(text: &str) -> Message {
        notification(
            DidOpenTextDocument::METHOD,
            serde_json::json!({"textDocument":
                {"uri": "untitled:a", "languageId": "yaml", "version": 1, "text": text}}),
        )
    }

    fn change(version: i32, text: &str) -> Message {
        notification(
            DidChangeTextDocument::METHOD,
            serde_json::json!({"textDocument": {"uri": "untitled:a", "version": version},
                "contentChanges": [{"text": text}]}),
        )
    }

    fn close() -> Message {
        notification(
            DidCloseTextDocument::METHOD,
            serde_json::json!({"textDocument": {"uri": "untitled:a"}}),
        )
    }

    /// Serves `messages`, all queued before the first is read, and returns the published
    /// parameters.
    fn session(config: LintConfig, messages: Vec<Message>) -> Vec<PublishDiagnosticsParams> {
        let (server, client) = Connection::memory();
        let handshake = [
            Request::new(
                1.into(),
                "initialize".to_owned(),
                serde_json::json!({
                    "capabilities": {}
                }),
            )
            .into(),
            notification("initialized", serde_json::json!({})),
        ];
        for message in handshake.into_iter().chain(messages) {
            client.sender.send(message).unwrap();
        }
        // Publishes what is pending
        client
            .sender
            .send(Request::new(2.into(), Shutdown::METHOD.to_owned(), ()).into())
            .unwrap();
        client
            .sender
            .send(notification(Exit::METHOD, serde_json::Value::Null))
            .unwrap();
        let mut workspace = Workspace {
            configured: config.clone(),
            file_filter: FileFilter::default(),
            plain: config,
            schema: None,
            open: BTreeMap::new(),
            dirty: BTreeMap::new(),
        };
        serve(&server, &mut workspace).unwrap();
        drop(server);
        client
            .receiver
            .iter()
            .filter_map(|message| match message {
                Message::Notification(n) => serde_json::from_value(n.params).ok(),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn queued_changes_are_linted_once_with_the_last_text() {
        let published = session(
            LintConfig::new(),
            vec![
                open("a: 1\n"),
                change(2, "b: 1  \n"),
                change(3, "c: 1\n"),
                change(4, "d: 1\nd: 2\n"),
            ],
        );
        let [only] = published.as_slice() else {
            panic!("{published:?}");
        };
        assert_eq!(only.version, Some(4));
        assert_eq!(only.diagnostics.len(), 1, "{only:?}");
    }

    #[test]
    fn a_change_closed_in_the_same_batch_publishes_only_the_emptying() {
        let published = session(
            LintConfig::new(),
            vec![open("a: 1\n"), change(2, "a: 1\na: 2\n"), close()],
        );
        let [only] = published.as_slice() else {
            panic!("{published:?}");
        };
        assert_eq!(only.diagnostics, []);
    }

    #[test]
    fn a_buffer_over_the_input_limit_has_one_diagnostic_at_the_start() {
        let limit = fast_yaml_core::limits::MaxInputBytes::new(8).unwrap();
        let published = session(
            LintConfig::new().with_max_input_bytes(limit),
            vec![open("a: 1  \nb: 2  \n")],
        );
        let [only] = published.as_slice() else {
            panic!("{published:?}");
        };
        let [diagnostic] = only.diagnostics.as_slice() else {
            panic!("{only:?}");
        };
        assert_eq!(diagnostic.range, Range::default());
    }
}
