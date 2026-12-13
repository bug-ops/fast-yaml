//! Acceptance tests for `fy lsp` (#767).

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const URI: &str = "file:///nonexistent-fy-accept/a.yaml";
const WAIT: Duration = Duration::from_secs(20);

struct Server {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

fn notification(method: &str, params: &Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

impl Server {
    fn start() -> Self {
        let mut child = Command::new(assert_cmd::cargo::cargo_bin!("fy"))
            .arg("lsp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, messages) = channel();
        thread::spawn(move || {
            loop {
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if stdout.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                if stdout.read_exact(&mut body).is_err() {
                    return;
                }
                if sender.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        let mut server = Self {
            child,
            stdin,
            messages,
        };
        server.send(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}}),
        ]);
        let initialized = server.response(1);
        assert_eq!(
            initialized["result"]["capabilities"]["textDocumentSync"]
                .as_u64()
                .or_else(|| {
                    initialized["result"]["capabilities"]["textDocumentSync"]["change"].as_u64()
                }),
            Some(1),
            "{initialized}"
        );
        server.send(&[notification("initialized", &json!({}))]);
        server
    }

    fn send(&mut self, messages: &[Value]) {
        let bytes: Vec<u8> = messages.iter().flat_map(frame).collect();
        self.stdin.write_all(&bytes).unwrap();
        self.stdin.flush().unwrap();
    }

    fn next(&self) -> Value {
        self.messages
            .recv_timeout(WAIT)
            .expect("no message from `fy lsp`")
    }

    fn response(&self, id: u64) -> Value {
        loop {
            let message = self.next();
            if message["id"] == id {
                return message;
            }
        }
    }

    fn open(&mut self, text: &str) -> Vec<Value> {
        self.send(&[notification(
            "textDocument/didOpen",
            &json!({"textDocument": {"uri": URI, "languageId": "yaml", "version": 1, "text": text}}),
        )]);
        self.diagnostics()
    }

    fn diagnostics(&self) -> Vec<Value> {
        loop {
            let message = self.next();
            if message["method"] == "textDocument/publishDiagnostics" {
                assert_eq!(message["params"]["uri"], URI);
                return message["params"]["diagnostics"].as_array().unwrap().clone();
            }
        }
    }

    fn exit_code(&mut self) -> Option<i32> {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("`fy lsp` did not exit");
    }
}

fn change(version: u32, text: &str) -> Value {
    notification(
        "textDocument/didChange",
        &json!({"textDocument": {"uri": URI, "version": version}, "contentChanges": [{"text": text}]}),
    )
}

#[test]
fn lsp_publishes_diagnostics_through_a_session_and_exits_cleanly() {
    let mut server = Server::start();
    let opened = server.open("a: 1\na: 2\n");
    let duplicate = opened
        .iter()
        .find(|d| d["code"] == "duplicate-key")
        .unwrap_or_else(|| panic!("{opened:?}"));
    assert_eq!(duplicate["source"], "fy");
    assert_eq!(duplicate["severity"], 1);
    assert_eq!(duplicate["range"]["start"]["line"], 1);

    server.send(&[
        change(2, "a: 1\n"),
        change(3, "a: 1\na: 2\n"),
        change(4, "a: 1\n"),
        notification(
            "textDocument/didClose",
            &json!({"textDocument": {"uri": URI}}),
        ),
        json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}),
    ]);
    let mut published = Vec::new();
    loop {
        let message = server.next();
        if message["id"] == 2 {
            break;
        }
        if message["method"] == "textDocument/publishDiagnostics" {
            published.push(message["params"]["diagnostics"].clone());
        }
    }
    assert_eq!(published.last(), Some(&json!([])), "{published:?}");
    server.send(&[json!({"jsonrpc": "2.0", "method": "exit"})]);
    assert_eq!(server.exit_code(), Some(0));
}

#[test]
fn lsp_reports_utf16_columns_with_bom_and_non_bmp_text() {
    let mut server = Server::start();
    let found = server.open("\u{FEFF}k: \"\u{1F600}\"   \n");
    let trailing = found
        .iter()
        .find(|d| d["code"] == "trailing-whitespace")
        .unwrap_or_else(|| panic!("{found:?}"));
    assert_eq!(
        trailing["range"],
        json!({"start": {"line": 0, "character": 8}, "end": {"line": 0, "character": 11}})
    );
}
