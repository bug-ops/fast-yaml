//! Acceptance tests: a JSON key named like `serde_json`'s number channel stays a key (#823).

use assert_cmd::{Command, cargo_bin_cmd};

const TOKEN: &str = "$serde_json::private::Number";

fn convert(json: &str) -> String {
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .args(["convert", "yaml"])
        .write_stdin(json)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{json}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// The YAML output read back as JSON.
fn round_trip(json: &str) -> serde_json::Value {
    let yaml = convert(json);
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .args(["convert", "json"])
        .write_stdin(yaml.clone())
        .output()
        .unwrap();
    assert!(output.status.success(), "{yaml}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[track_caller]
fn assert_round_trips(json: &str) {
    let expected: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(round_trip(json), expected, "{json}");
}

#[test]
fn a_sole_number_token_key_is_a_mapping() {
    let yaml = convert(&format!(r#"{{"{TOKEN}": "12"}}"#));
    assert!(yaml.contains(TOKEN), "{yaml}");
    assert!(yaml.contains("'12'") || yaml.contains("\"12\""), "{yaml}");
}

#[test]
fn a_leading_number_token_key_is_a_mapping() {
    let yaml = convert(&format!(r#"{{"{TOKEN}": "12", "b": 2}}"#));
    assert!(yaml.contains(TOKEN) && yaml.contains("b: 2"), "{yaml}");
}

#[test]
fn a_nested_or_escaped_number_token_key_is_a_mapping() {
    for json in [
        format!(r#"{{"a": [{{"{TOKEN}": "1.5"}}]}}"#),
        r#"{"\u0024serde_json::private::Number": "12"}"#.to_owned(),
    ] {
        let yaml = convert(&json);
        assert!(yaml.contains(TOKEN), "{json}: {yaml}");
    }
}

#[test]
fn numbers_stay_exact() {
    for number in ["123456789012345678901234567890", "1.5", "-0.25"] {
        let yaml = convert(&format!(r#"{{"n": {number}, "{TOKEN}": "x"}}"#));
        assert!(yaml.contains(&format!("n: {number}\n")), "{yaml}");
    }
    assert_round_trips(r#"{"n": 1, "m": [2.5]}"#);
}
