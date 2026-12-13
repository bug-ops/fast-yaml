//! Acceptance tests for lint budgets (#804, #805), auto-fix (#765) and schema validation (#766).

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::cargo_bin_cmd;
use serde_json::Value as Json;
use tempfile::TempDir;

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str], stdin: &str) -> Run {
    let output = cargo_bin_cmd!("fy")
        .args(args)
        .write_stdin(stdin)
        .output()
        .unwrap();
    let run = Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy_owned(output.stdout),
        stderr: String::from_utf8_lossy_owned(output.stderr),
    };
    assert!(
        !run.stderr.contains("unexpected argument"),
        "{args:?}: {}",
        run.stderr
    );
    run
}

fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn diagnostics(run: &Run) -> Vec<Json> {
    serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {}", run.stderr))
}

fn with_code<'a>(found: &'a [Json], code: &str) -> Vec<&'a Json> {
    found.iter().filter(|d| d["code"] == code).collect()
}

#[test]
fn lint_caps_diagnostics_at_ten_thousand_by_default() {
    let dir = TempDir::new().unwrap();
    let file = write(dir.path(), "a.yaml", &"- 1 \n".repeat(10_100));
    let found = diagnostics(&run(
        &["lint", "--no-config", "--format", "json", text(&file)],
        "",
    ));
    assert!(found.len() <= 10_001, "{}", found.len());
    assert!(found.len() >= 10_000, "{}", found.len());
}

#[test]
fn lint_fails_over_the_node_budget_and_names_the_flag() {
    let over = run(
        &["lint", "--no-config", "--max-lint-nodes", "10"],
        &"- 1\n".repeat(100),
    );
    assert_ne!(over.code, Some(0), "{}", over.stdout);
    let output = format!("{}{}", over.stdout, over.stderr);
    assert!(output.contains("--max-lint-nodes"), "{output}");

    let under = run(
        &["lint", "--no-config", "--max-lint-nodes", "1000"],
        "- 1\n",
    );
    assert_eq!(under.code, Some(0), "{}{}", under.stdout, under.stderr);
}

const FIX_CONFIG: &str = "rules:
  trailing-whitespace: enable
  new-line-at-end-of-file: enable
  new-lines:
    type: unix
  empty-lines:
    max: 1
  document-start:
    present: true
  document-end:
    present: true
  comments:
    require-starting-space: true
    min-spaces-from-content: 2
  colons: enable
  commas: enable
  hyphens: enable
  braces: enable
  brackets: enable
";

fn fix_project(source: &str) -> (TempDir, PathBuf, PathBuf) {
    let dir = TempDir::new().unwrap();
    let config = write(dir.path(), "lint.yaml", FIX_CONFIG);
    let file = write(dir.path(), "a.yaml", source);
    (dir, config, file)
}

fn lint_file(config: &Path, file: &Path, extra: &[&str]) -> Run {
    let mut args = vec!["lint", "--config", text(config), "--format", "json"];
    args.extend_from_slice(extra);
    args.push(text(file));
    run(&args, "")
}

fn data(path: &Path) -> String {
    run(&["convert", "json", text(path)], "").stdout
}

#[test]
fn lint_fix_repairs_every_safe_rule_and_is_idempotent() {
    for (rule, source) in [
        ("trailing-whitespace", "---\na: 1  \n...\n"),
        ("new-line-at-end-of-file", "---\na: 1\n..."),
        ("new-lines", "---\r\na: 1\r\n...\r\n"),
        ("empty-lines", "---\na: 1\n\n\n\nb: 2\n...\n"),
        ("document-start", "a: 1\n...\n"),
        ("document-end", "---\na: 1\n"),
        ("comments", "---\na: 1 #c\n...\n"),
        ("colons", "---\na :   1\n...\n"),
        ("commas", "---\na: [1 ,2]\n...\n"),
        ("hyphens", "---\n-   a\n...\n"),
        ("braces", "---\na: { b: 1 }\n...\n"),
        ("brackets", "---\na: [ 1 ]\n...\n"),
    ] {
        let (_dir, config, file) = fix_project(source);
        let before = diagnostics(&lint_file(&config, &file, &[]));
        assert!(!with_code(&before, rule).is_empty(), "{rule}: {before:?}");
        let original = data(&file);

        lint_file(&config, &file, &["--fix"]);
        let fixed = fs::read_to_string(&file).unwrap();
        let after = diagnostics(&lint_file(&config, &file, &[]));
        assert!(with_code(&after, rule).is_empty(), "{rule}: {fixed:?}");
        assert_eq!(data(&file), original, "{rule}: {fixed:?}");

        lint_file(&config, &file, &["--fix"]);
        assert_eq!(fs::read_to_string(&file).unwrap(), fixed, "{rule}");
    }
}

#[test]
fn lint_fix_leaves_block_scalar_content_alone() {
    let (_dir, config, file) = fix_project("---\na: |\n  keep  \n  x\nb: 1   \n...\n");
    let out = lint_file(&config, &file, &["--fix"]);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\na: |\n  keep  \n  x\nb: 1\n...\n"
    );
    assert!(!out.stderr.contains("fix rejected"), "{}", out.stderr);
}

#[test]
fn lint_fix_accepts_shifted_lines_and_keeps_unfixable_diagnostics() {
    let (_dir, config, file) = fix_project("a: 0\n\n\n\n\nz: 0\nb: 1\nb: 2\n");
    lint_file(&config, &file, &["--fix"]);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\na: 0\n\nz: 0\nb: 1\nb: 2\n...\n"
    );
    let after = diagnostics(&lint_file(&config, &file, &[]));
    assert!(!with_code(&after, "key-ordering").is_empty(), "{after:?}");
    assert!(!with_code(&after, "duplicate-key").is_empty(), "{after:?}");
}

#[test]
fn lint_diff_previews_without_writing() {
    let (_dir, config, file) = fix_project("---\na: 1  \n...\n");
    let out = lint_file(&config, &file, &["--diff"]);
    assert_eq!(out.code, Some(1), "{}", out.stderr);
    assert!(out.stdout.contains("@@"), "{}", out.stdout);
    assert!(out.stdout.contains("-a: 1  \n"), "{}", out.stdout);
    assert!(out.stdout.contains("+a: 1\n"), "{}", out.stdout);
    assert_eq!(fs::read_to_string(&file).unwrap(), "---\na: 1  \n...\n");

    fs::write(&file, "---\na: 1\n...\n").unwrap();
    let clean = lint_file(&config, &file, &["--diff"]);
    assert_eq!(clean.code, Some(0), "{}", clean.stderr);
    assert!(clean.stdout.is_empty(), "{}", clean.stdout);
}

#[test]
fn lint_fix_refuses_stdin() {
    let out = run(&["lint", "--no-config", "--fix"], "a: 1  \n");
    assert_eq!(out.code, Some(2), "{}", out.stderr);
}

#[cfg(unix)]
#[test]
fn lint_fix_refuses_hard_links_in_walks_and_symlinks() {
    let source = "a: 1  \n";
    let dir = TempDir::new().unwrap();
    let original = write(dir.path(), "outside/a.yaml", source);
    fs::create_dir(dir.path().join("tree")).unwrap();
    fs::hard_link(&original, dir.path().join("tree/a.yaml")).unwrap();
    let link = dir.path().join("link.yaml");
    std::os::unix::fs::symlink(&original, &link).unwrap();

    let tree = dir.path().join("tree");
    for target in [&tree, &link] {
        let out = run(&["lint", "--no-config", "--fix", text(target)], "");
        assert_ne!(out.code, Some(0), "{}: {}", target.display(), out.stderr);
        assert_eq!(fs::read_to_string(&original).unwrap(), source);
    }
}

const SCHEMA: &str =
    r#"{"type":"object","properties":{"port":{"type":"integer"}},"required":["port"]}"#;

fn schema_lint(schema: &Path, file: &Path) -> Run {
    run(
        &[
            "lint",
            "--no-config",
            "--format",
            "json",
            "--schema",
            text(schema),
            text(file),
        ],
        "",
    )
}

#[test]
fn lint_schema_reports_the_instance_position_in_each_document() {
    let dir = TempDir::new().unwrap();
    let schema = write(dir.path(), "s.json", SCHEMA);
    let valid = write(dir.path(), "ok.yaml", "port: 80\n");
    let found = diagnostics(&schema_lint(&schema, &valid));
    assert!(with_code(&found, "schema").is_empty(), "{found:?}");

    let invalid = write(dir.path(), "bad.yaml", "port: 80\n---\nport: nope\n");
    let out = schema_lint(&schema, &invalid);
    assert_eq!(out.code, Some(2), "{}", out.stderr);
    let found = diagnostics(&out);
    let errors = with_code(&found, "schema");
    assert_eq!(errors.len(), 1, "{found:?}");
    assert_eq!(errors[0]["span"]["start"]["line"], 3);
    assert_eq!(errors[0]["span"]["start"]["column"], 7);
}

#[test]
fn lint_schema_follows_sibling_refs() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "port.json", r#"{"type":"integer"}"#);
    let schema = write(
        dir.path(),
        "s.json",
        r#"{"properties":{"port":{"$ref":"port.json"}}}"#,
    );
    let file = write(dir.path(), "a.yaml", "port: nope\n");
    let found = diagnostics(&schema_lint(&schema, &file));
    assert_eq!(with_code(&found, "schema").len(), 1, "{found:?}");
}

#[test]
fn lint_schema_refuses_refs_that_leave_the_schema_directory() {
    let dir = TempDir::new().unwrap();
    let outside = write(dir.path(), "x.json", "{}");
    let file = write(dir.path(), "a.yaml", "port: 1\n");
    fs::create_dir(dir.path().join("schemas")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.path().join("schemas/escape.json")).unwrap();

    let absolute = format!(r#"{{"$ref":"file://{}"}}"#, outside.display());
    let mut cases = vec![
        r#"{"$ref":"../x.json"}"#.to_owned(),
        r#"{"$ref":"https://example.invalid/x.json"}"#.to_owned(),
        r#"{"$id":"https://example.invalid/s.json","$ref":"port.json"}"#.to_owned(),
    ];
    if cfg!(unix) {
        cases.push(absolute);
        cases.push(r#"{"$ref":"escape.json"}"#.to_owned());
    }
    for (index, schema) in cases.iter().enumerate() {
        let mut name = String::new();
        write!(name, "schemas/s{index}.json").unwrap();
        let schema_path = write(dir.path(), &name, schema);
        let out = schema_lint(&schema_path, &file);
        assert_eq!(out.code, Some(1), "{schema}: {}", out.stderr);
    }
}

#[test]
fn lint_schema_path_is_config_relative_and_overridable() {
    let dir = TempDir::new().unwrap();
    let config = write(
        dir.path(),
        "conf/lint.yaml",
        "rules:\n  schema:\n    path: s.json\n",
    );
    write(dir.path(), "conf/s.json", SCHEMA);
    let lax = write(dir.path(), "lax.json", "{}");
    let file = write(dir.path(), "a.yaml", "port: nope\n");

    let from_config = lint_file(&config, &file, &[]);
    assert_eq!(
        with_code(&diagnostics(&from_config), "schema").len(),
        1,
        "{}",
        from_config.stdout
    );
    let overridden = lint_file(&config, &file, &["--schema", text(&lax)]);
    let found = diagnostics(&overridden);
    assert!(with_code(&found, "schema").is_empty(), "{found:?}");
}
