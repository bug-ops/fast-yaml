//! The exit code of `fy lsp`.

use assert_cmd::cargo_bin_cmd;

fn framed(messages: &[&str]) -> String {
    messages
        .iter()
        .map(|body| format!("Content-Length: {}\r\n\r\n{body}", body.len()))
        .collect::<Vec<_>>()
        .concat()
}

#[test]
fn exit_without_shutdown_and_a_closed_input_fail() {
    let initialize =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#;
    let initialized = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;
    let exit = r#"{"jsonrpc":"2.0","method":"exit"}"#;
    for messages in [
        &[initialize, initialized, exit][..],
        &[initialize, initialized],
    ] {
        cargo_bin_cmd!("fy")
            .arg("lsp")
            .write_stdin(framed(messages))
            .timeout(std::time::Duration::from_secs(30))
            .assert()
            .code(1);
    }
}
