//! End-to-end tests for typed rule configuration in `fy lint --config` (#324, #327).

use std::path::{Path, PathBuf};

use assert_cmd::{Command, cargo_bin_cmd};
use predicates::prelude::*;
use tempfile::TempDir;

fn fixture(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fast-yaml-linter/tests/fixtures/config")
        .join(relative)
}

fn lint(config: &Path) -> Command {
    let mut cmd = cargo_bin_cmd!("fy");
    cmd.args(["lint", "--config"]).arg(config);
    cmd
}

#[test]
fn issue_324_document_start_present_true_is_enforced() {
    lint(&fixture("valid/bool-forms.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(2)
        .stdout(predicate::str::contains("document-start"))
        .stdout(predicate::str::contains("missing document start marker"));
}

#[test]
fn document_start_present_true_accepts_marker() {
    lint(&fixture("valid/bool-forms.yaml"))
        .write_stdin("---\na: 1\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("document-start").not());
}

#[test]
fn issue_324_quote_type_typo_fails_with_rule_and_key() {
    lint(&fixture("invalid/quote-type-typo.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("quoted-strings"))
        .stderr(predicate::str::contains("quote-type"))
        .stderr(predicate::str::contains("singel"));
}

#[test]
fn invalid_configs_fail_with_actionable_messages() {
    for (file, needles) in [
        ("unknown-rule.yaml", &["no-such-rule"][..]),
        ("wrong-type.yaml", &["line-length", "max"][..]),
        ("unknown-option.yaml", &["line-length", "maxx"][..]),
        (
            "always-extra-allowed.yaml",
            &["quoted-strings", "extra-allowed"][..],
        ),
        ("bad-severity.yaml", &["braces", "loud"][..]),
        ("null-option.yaml", &["quoted-strings", "quote-type"][..]),
    ] {
        let mut assertion = lint(&fixture(&format!("invalid/{file}")))
            .write_stdin("a: 1\n")
            .assert()
            .code(1);
        for needle in needles {
            assertion = assertion.stderr(predicate::str::contains(*needle));
        }
    }
}

#[test]
fn config_with_invalid_yaml_exits_one() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules: [broken yaml: {");
    lint(&config)
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("failed to parse config file"));
}

#[test]
fn config_rules_must_be_a_mapping() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules: 5\n");
    lint(&config)
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("mapping of rule names"));
}

#[test]
fn top_level_typo_in_config_exits_one() {
    lint(&fixture("invalid/top-level-typo.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("rulez"))
        .stderr(predicate::str::contains("'rules'"));
}

#[test]
fn extending_a_missing_config_file_is_reported() {
    lint(&fixture("invalid/yamllint-extends.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("extends"))
        .stderr(predicate::str::contains("base.yaml"));
}

#[test]
fn inert_extra_required_is_rejected() {
    lint(&fixture("invalid/inert-extra-required.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("extra-required"))
        .stderr(predicate::str::contains("cannot be combined"));
}

#[test]
fn bad_severity_message_appears_once() {
    let output = lint(&fixture("invalid/bad-severity.yaml"))
        .write_stdin("a: 1\n")
        .assert()
        .code(1)
        .get_output()
        .stderr
        .clone();
    let text = String::from_utf8(output).unwrap();
    assert_eq!(text.matches("unknown severity 'loud'").count(), 1, "{text}");
}

#[test]
fn every_valid_fixture_config_is_accepted() {
    for name in [
        "full.yaml",
        "bool-forms.yaml",
        "shorthands.yaml",
        "quoted-regex.yaml",
        "document-end-forbidden.yaml",
    ] {
        lint(&fixture(&format!("valid/{name}")))
            .write_stdin("a: 1\n")
            .assert()
            .code(predicate::in_iter([0, 2]));
    }
}

fn config_in(dir: &TempDir, content: &str) -> PathBuf {
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn line_length_max_from_config_applies() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules:\n  line-length:\n    max: 20\n");
    lint(&config)
        .write_stdin("key: this line is longer than twenty characters\n")
        .assert()
        .code(2)
        .stdout(predicate::str::contains("line-length"));
}

#[test]
fn line_length_null_max_disables_the_limit() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules:\n  line-length:\n    max: ~\n");
    lint(&config)
        .write_stdin(format!("key: {}\n", "x".repeat(300)))
        .assert()
        .success()
        .stdout(predicate::str::contains("line-length").not());
}

#[test]
fn indent_size_from_config_applies() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules:\n  indentation:\n    indent-size: 4\n");
    lint(&config)
        .write_stdin("a:\n  b: 1\n")
        .assert()
        .code(2)
        .stdout(predicate::str::contains("indentation"));
}

#[test]
fn cli_max_line_length_overrides_config() {
    let dir = TempDir::new().unwrap();
    let config = config_in(&dir, "rules:\n  line-length:\n    max: 20\n");
    lint(&config)
        .args(["--max-line-length", "200"])
        .write_stdin("key: this line is longer than twenty characters\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("line-length").not());
}

#[test]
fn cli_rejects_invalid_numeric_overrides() {
    for args in [
        ["--max-line-length", "0"],
        ["--indent-size", "0"],
        ["--indent-size", "256"],
    ] {
        cargo_bin_cmd!("fy")
            .arg("lint")
            .args(args)
            .write_stdin("a: 1\n")
            .assert()
            .code(2);
    }
}

#[test]
fn disabled_rules_suppress_diagnostics() {
    let dir = TempDir::new().unwrap();
    let config = config_in(
        &dir,
        "rules:\n  document-start:\n    present: true\n    enabled: false\n  trailing-whitespace: disable\n",
    );
    lint(&config)
        .write_stdin("a: 1 \n")
        .assert()
        .success()
        .stdout(predicate::str::contains("document-start").not())
        .stdout(predicate::str::contains("trailing-whitespace").not());
}

#[test]
fn deeply_nested_config_fails_fast() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("deep.yaml");
    let nested = format!("rules: {}1{}\n", "[".repeat(100_000), "]".repeat(100_000));
    std::fs::write(&config, nested).unwrap();

    lint(&config)
        .write_stdin("a: 1\n")
        .assert()
        .failure()
        .stderr(predicate::str::contains("flow collection nesting exceeds"));
}

/// A project directory whose discovered config names the schema `path`.
fn project(dir: &Path, path: &str) {
    std::fs::write(
        dir.join(".fast-yaml.yaml"),
        format!("rules:\n  schema:\n    path: '{path}'\n"),
    )
    .unwrap();
    std::fs::write(dir.join("a.yaml"), "a: 1\n").unwrap();
}

fn lint_in(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    cargo_bin_cmd!("fy")
        .current_dir(dir)
        .arg("lint")
        .args(args)
        .arg("a.yaml")
        .assert()
}

const STRING_A: &str = r#"{"properties": {"a": {"type": "string"}}}"#;

#[test]
fn a_discovered_config_cannot_name_a_schema_outside_its_directory() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("project");
    std::fs::create_dir(&dir).unwrap();
    let outside = root.path().join("outside.json");
    std::fs::write(&outside, STRING_A).unwrap();
    for path in ["../outside.json", outside.to_str().unwrap()] {
        project(&dir, path);
        lint_in(&dir, &[]).code(1).stderr(predicate::str::contains(
            "directory of the discovered config",
        ));
    }
    // A config or a schema the user names is not restricted
    lint_in(&dir, &["--config", ".fast-yaml.yaml"]).code(2);
    lint_in(&dir, &["--schema", "../outside.json"]).code(2);
}

#[cfg(unix)]
#[test]
fn a_discovered_schema_cannot_escape_through_a_symlink() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("project");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(root.path().join("outside.json"), STRING_A).unwrap();
    std::os::unix::fs::symlink("../outside.json", dir.join("link.json")).unwrap();
    project(&dir, "link.json");
    lint_in(&dir, &[]).code(1).stderr(predicate::str::contains(
        "directory of the discovered config",
    ));
}

#[test]
fn a_discovered_schema_inside_the_directory_applies_and_keeps_its_refs_there() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("project");
    std::fs::create_dir_all(dir.join("schemas")).unwrap();
    std::fs::write(dir.join("schemas/s.json"), STRING_A).unwrap();
    project(&dir, "schemas/s.json");
    lint_in(&dir, &[])
        .code(2)
        .stdout(predicate::str::contains("schema"));

    std::fs::write(root.path().join("outside.json"), STRING_A).unwrap();
    std::fs::write(
        dir.join("schemas/s.json"),
        r#"{"$ref": "../../outside.json"}"#,
    )
    .unwrap();
    lint_in(&dir, &[])
        .code(1)
        .stderr(predicate::str::contains("refused"));
}

#[test]
fn a_discovered_config_cannot_raise_the_diagnostic_cap() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "max-diagnostics: 1000000000\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("a.yaml"), "- 1 \n".repeat(10_050)).unwrap();
    lint_in(dir.path(), &[])
        .stderr(predicate::str::contains("ignoring 'max-diagnostics'"))
        .stdout(predicate::str::contains("diagnostic-limit"));
    lint_in(dir.path(), &["--config", ".fast-yaml.yaml"])
        .stdout(predicate::str::contains("diagnostic-limit").not());
}

#[test]
fn a_discovered_schema_is_matched_in_linear_time() {
    let dir = TempDir::new().unwrap();
    project(dir.path(), "s.json");
    let schema = dir.path().join("s.json");
    std::fs::write(&schema, r#"{"properties": {"a": {"pattern": "^(?=x)x"}}}"#).unwrap();
    lint_in(dir.path(), &[])
        .code(1)
        .stderr(predicate::str::contains("look-around"));
    lint_in(dir.path(), &["--schema", "s.json"]).code(0);

    // Exponential for a backtracking engine
    let patterns = vec![r#"{"pattern": "^((a|a)*)c$"}"#; 100].join(",");
    std::fs::write(
        &schema,
        format!(r#"{{"items": {{"anyOf": [{patterns}, {{"type": "string"}}]}}}}"#),
    )
    .unwrap();
    let long = format!("- {}\n", "a".repeat(40)).repeat(2_000);
    std::fs::write(dir.path().join("a.yaml"), long).unwrap();
    lint_in(dir.path(), &[]).code(0);
}

/// `levels` definitions, each applying the next one twice.
fn doubling_chain(levels: usize) -> String {
    let definitions: Vec<String> = (0..levels)
        .map(|i| {
            let next = format!(r##"{{"$ref": "#/$defs/d{}"}}"##, i + 1);
            format!(r#""d{i}": {{"anyOf": [{next}, {next}]}}"#)
        })
        .collect();
    format!(
        r##"{{"$defs": {{{}, "d{levels}": {{"type": "string"}}}}, "$ref": "#/$defs/d0"}}"##,
        definitions.join(",")
    )
}

fn refused_as_costly(dir: &Path, schema: &str) {
    std::fs::write(dir.join("s.json"), schema).unwrap();
    lint_in(dir, &[]).code(1).stderr(predicate::str::contains(
        "of a discovered config file is refused",
    ));
}

#[test]
fn a_discovered_schema_of_exponential_cost_is_refused() {
    let dir = TempDir::new().unwrap();
    project(dir.path(), "s.json");
    refused_as_costly(dir.path(), &doubling_chain(22));
    // Twice over per level of nesting of the instance
    let branch = r##"{"items": {"$ref": "#"}}"##;
    refused_as_costly(dir.path(), &format!(r#"{{"anyOf": [{branch}, {branch}]}}"#));
    refused_as_costly(
        dir.path(),
        r##"{"properties": {"a": {"$ref": "#"}}, "patternProperties": {"a": {"$ref": "#"}}}"##,
    );
    refused_as_costly(dir.path(), r##"{"allOf": [{"$ref": "#"}]}"##);
    // Through another file, an anchor and an `$id`
    std::fs::write(dir.path().join("chain.json"), doubling_chain(22)).unwrap();
    refused_as_costly(dir.path(), r#"{"$ref": "chain.json"}"#);

    std::fs::write(dir.path().join("s.json"), doubling_chain(10)).unwrap();
    lint_in(dir.path(), &[]).code(2);
    std::fs::write(dir.path().join("s.json"), doubling_chain(14)).unwrap();
    lint_in(dir.path(), &["--schema", "s.json"]).code(2);
}

#[test]
fn a_discovered_recursive_schema_that_does_not_branch_applies() {
    let dir = TempDir::new().unwrap();
    project(dir.path(), "s.json");
    let tree = r##"{
        "$id": "https://example.com/tree.json",
        "$defs": {"node": {"$anchor": "node", "oneOf": [
            {"type": "string"},
            {"type": "array", "items": {"$ref": "#node"}},
            {"type": "object", "additionalProperties": {"$ref": "#node"},
             "properties": {"left": {"$ref": "#node"}, "right": {"$ref": "#/$defs/node"}}}
        ]}},
        "$ref": "#node"
    }"##;
    std::fs::write(dir.path().join("s.json"), tree).unwrap();
    std::fs::write(dir.path().join("a.yaml"), "left: [x, {right: y}]\nz: w\n").unwrap();
    lint_in(dir.path(), &[]).code(0);
    std::fs::write(dir.path().join("a.yaml"), "left: [x, {right: 1}]\n").unwrap();
    lint_in(dir.path(), &[]).code(2);
}
