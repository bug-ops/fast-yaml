//! Acceptance tests for comment preservation (#764) and formatter style options (#768).

use std::fs;

use assert_cmd::cargo_bin_cmd;
use tempfile::TempDir;

const US_001: &str =
    "# service config\nname:   demo   # inline note\nitems:\n  - a\n  # keep this\n  - b\n";
const US_001_FORMATTED: &str =
    "# service config\nname: demo # inline note\nitems:\n  - a\n  # keep this\n  - b\n";

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn fy(subcommand: &str, args: &[&str], stdin: &str) -> Run {
    let output = cargo_bin_cmd!("fy")
        .arg(subcommand)
        .args(args)
        .write_stdin(stdin)
        .output()
        .unwrap();
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy_owned(output.stdout),
        stderr: String::from_utf8_lossy_owned(output.stderr),
    }
}

fn formatted(args: &[&str], stdin: &str) -> String {
    let run = fy("format", args, stdin);
    assert_eq!(run.code, Some(0), "{stdin:?}: {}", run.stderr);
    run.stdout
}

fn with_config(config: &str, args: &[&str], stdin: &str) -> Run {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("fy.yaml");
    fs::write(&path, config).unwrap();
    let mut all = vec!["--config", path.to_str().unwrap()];
    all.extend_from_slice(args);
    fy("format", &all, stdin)
}

fn json(source: &str) -> String {
    let run = fy("convert", &["json"], source);
    assert_eq!(run.code, Some(0), "{source:?}: {}", run.stderr);
    run.stdout
}

fn comments(source: &str) -> Vec<&str> {
    let mut found: Vec<&str> = source
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            if line.trim_start().starts_with('#') {
                Some(line.trim_start())
            } else {
                line.find(" #").map(|at| &line[at + 1..])
            }
        })
        .collect();
    found.sort_unstable();
    found
}

#[test]
fn format_keeps_comments_in_place() {
    assert_eq!(formatted(&[], US_001), US_001_FORMATTED);
}

#[test]
fn format_is_idempotent_and_preserves_data_and_comments() {
    for source in [
        "# CI\nname: ci\non:\n  push:\n    branches: [main] # only main\njobs:\n  test:\n    steps:\n      # checkout first\n      - uses: actions/checkout@v4\n      - run: |\n          echo '# not a comment'\n",
        "# Deployment\napiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web # name\n  annotations:\n    url: \"http://x.test/a # b\"\nspec:\n  replicas: 3\n  # template\n  template: {}\n# trailing\n",
        "services:\n  db: &db # anchor\n    image: postgres\n    environment: # env\n      - A=1\n  # second\n  web:\n    <<: *db\n",
        "# values\nreplicaCount: 1\n---\n# second document\nimage:\n  tag: 'v1#2' # tag\n...\n# end\n",
    ] {
        let once = formatted(&[], source);
        assert_eq!(formatted(&[], &once), once, "{source:?}");
        assert_eq!(comments(&once), comments(source), "{source:?} -> {once:?}");
        assert_eq!(json(&once), json(source), "{source:?} -> {once:?}");
    }
}

// A comment-only stream holds no document, so it has no data to compare (#844).
#[test]
fn format_keeps_a_comment_only_stream() {
    assert_eq!(formatted(&[], "# only a comment\n"), "# only a comment\n");
}

#[test]
fn format_keeps_line_breaks_after_inline_comments() {
    for source in [
        "key: # c\n  value\n",
        "- # c\n  a: 1\n",
        "k: &a # c\n  v\n",
        "k: !!str # c\n  v\n",
        "--- # c\nfoo\n",
        "a:\n  # c\n  v\n",
    ] {
        assert_eq!(formatted(&[], source), source);
    }
    let block = "key: # c\n  |\n    x\n";
    let once = formatted(&[], block);
    assert!(once.contains("# c"), "{once:?}");
    assert_eq!(json(&once), json(block), "{once:?}");
}

#[test]
fn format_reindents_comments_and_accepts_crlf() {
    assert_eq!(
        formatted(&["--indent=4"], "a:\n  # c\n  b: 1\n"),
        "a:\n    # c\n    b: 1\n"
    );
    let out = formatted(&[], "a: 1 # c\r\n# d\r\nb: 2\r\n");
    assert_eq!(comments(&out), ["# c", "# d"], "{out:?}");
    let directive = formatted(&[], "%YAML 1.2 # v\n---\na: 1\n");
    assert!(directive.contains("%YAML 1.2 # v"), "{directive:?}");
}

#[test]
fn format_refuses_unsupported_explicit_key_comment_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.yaml");
    let source = "? - a # c\n  - b\n: v\n";
    fs::write(&file, source).unwrap();
    let run = fy("format", &["-i", file.to_str().unwrap()], "");
    assert_eq!(run.code, Some(1), "{}", run.stderr);
    assert!(run.stderr.contains("comment"), "{}", run.stderr);
    assert!(
        !run.stderr.contains("comments that formatting would strip"),
        "{}",
        run.stderr
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
}

#[test]
fn format_applies_the_configured_quote_style() {
    let single = with_config(
        "format:\n  quote-style: single\n",
        &[],
        "a: \"x\"\nb: \"it's\"\nc: \"x\\ny\"\nd: plain\n",
    );
    assert_eq!(single.code, Some(0), "{}", single.stderr);
    assert_eq!(
        single.stdout,
        "a: 'x'\nb: 'it''s'\nc: \"x\\ny\"\nd: plain\n"
    );

    let double = with_config(
        "format:\n  quote-style: double\n",
        &[],
        "a: 'x'\nb: 'it''s'\nc: plain\n",
    );
    assert_eq!(double.code, Some(0), "{}", double.stderr);
    assert_eq!(double.stdout, "a: \"x\"\nb: \"it's\"\nc: plain\n");
}

#[test]
fn format_applies_the_blank_line_policy() {
    let source = "a: 1\n\n\n\nb: 2\n";
    assert_eq!(formatted(&[], source), "a: 1\n\nb: 2\n");
    for (value, expected) in [("0", "a: 1\nb: 2\n"), ("preserve", source)] {
        let run = with_config(&format!("format:\n  blank-lines: {value}\n"), &[], source);
        assert_eq!(run.code, Some(0), "{value}: {}", run.stderr);
        assert_eq!(run.stdout, expected, "{value}");
    }
    assert_eq!(
        formatted(&["--strip-comments"], "a: 1\n\n# c\n\n\nb: 2\n"),
        "a: 1\n\nb: 2\n"
    );
}

#[test]
fn format_ignore_keeps_the_entry_verbatim() {
    let source = "# fy: format-ignore\nkey:    [1,  2]  # keep\nb:    1\n";
    let once = formatted(&[], source);
    assert_eq!(once, "# fy: format-ignore\nkey:    [1,  2]  # keep\nb: 1\n");
    assert_eq!(formatted(&[], &once), once);
}

#[test]
fn lint_accepts_the_format_ignore_directive() {
    let run = fy(
        "lint",
        &["--no-config", "--format", "parsable"],
        "# fy: format-ignore\na: 1\n",
    );
    assert!(!run.stdout.contains("lint-directive"), "{}", run.stdout);
}

#[test]
fn format_config_section_is_validated_and_inherited() {
    let unknown = with_config("format:\n  quote-styel: single\n", &[], "a: 1\n");
    assert_eq!(unknown.code, Some(1), "{}", unknown.stderr);
    assert!(unknown.stderr.contains("quote-styel"), "{}", unknown.stderr);

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("base.yaml"),
        "format:\n  quote-style: single\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("child.yaml"),
        "extends: base.yaml\nformat:\n  blank-lines: 0\n",
    )
    .unwrap();
    let child = dir.path().join("child.yaml");
    let inherited = fy(
        "format",
        &["--config", child.to_str().unwrap()],
        "a: \"x\"\n\nb: 1\n",
    );
    assert_eq!(inherited.code, Some(0), "{}", inherited.stderr);
    assert_eq!(inherited.stdout, "a: 'x'\nb: 1\n");

    assert_eq!(
        formatted(&["--no-config"], "a: \"x\"\n\nb: 1\n"),
        "a: \"x\"\n\nb: 1\n"
    );
}
