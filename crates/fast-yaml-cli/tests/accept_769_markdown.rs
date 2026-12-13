//! Acceptance tests for YAML embedded in Markdown (`--markdown`, #769).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use tempfile::TempDir;

fn fy() -> Command {
    let mut cmd = cargo_bin_cmd!("fy");
    cmd.env("NO_COLOR", "1");
    cmd
}

fn file(dir: &TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    path
}

fn lint_json(dir: &TempDir, content: &str) -> (Option<i32>, Vec<serde_json::Value>) {
    let path = file(dir, "doc.md", content);
    let output = fy()
        .current_dir(dir.path())
        .args(["lint", "--markdown", "--format", "json"])
        .arg(&path)
        .output()
        .unwrap();
    (output.status.code(), diagnostics(&output))
}

fn diagnostics(output: &Output) -> Vec<serde_json::Value> {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "no JSON report ({e}): stdout {:?}, stderr {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// `(code, line, column, byte offset)` of every diagnostic.
fn places(diagnostics: &[serde_json::Value]) -> Vec<(String, u64, u64, u64)> {
    diagnostics
        .iter()
        .map(|d| {
            let start = &d["span"]["start"];
            (
                d["code"].as_str().unwrap().to_owned(),
                start["line"].as_u64().unwrap(),
                start["column"].as_u64().unwrap(),
                start["offset"].as_u64().unwrap(),
            )
        })
        .collect()
}

fn second(content: &str, needle: &str) -> u64 {
    content.match_indices(needle).nth(1).unwrap().0 as u64
}

/// Formats `content` in place and returns the output and the file afterwards.
fn format_in_place(dir: &TempDir, content: &str) -> (Output, String) {
    let path = file(dir, "doc.md", content);
    let output = fy()
        .current_dir(dir.path())
        .args(["format", "--markdown", "--in-place"])
        .arg(&path)
        .output()
        .unwrap();
    (output, fs::read_to_string(&path).unwrap())
}

#[track_caller]
fn assert_formats(content: &str, expected: &str) {
    let dir = TempDir::new().unwrap();
    let (output, after) = format_in_place(&dir, content);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(after, expected);
    let (output, again) = format_in_place(&dir, &after);
    assert!(output.status.success());
    assert_eq!(again, expected, "not idempotent");
}

/// The content has no YAML block: lint is clean and format leaves it byte-identical.
#[track_caller]
fn assert_no_blocks(content: &str) {
    let dir = TempDir::new().unwrap();
    let (code, found) = lint_json(&dir, content);
    assert_eq!((code, found.len()), (Some(0), 0), "{content:?}: {found:?}");
    let (output, after) = format_in_place(&dir, content);
    assert!(
        output.status.success(),
        "{content:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(after, content);
}

#[track_caller]
fn assert_duplicate_key(content: &str, line: u64, column: u64) {
    let dir = TempDir::new().unwrap();
    let (code, found) = lint_json(&dir, content);
    assert_eq!(code, Some(2), "{content:?}: {found:?}");
    assert_eq!(
        places(&found),
        [(
            "duplicate-key".to_owned(),
            line,
            column,
            second(content, "a:")
        )],
        "{content:?}"
    );
}

#[test]
fn lint_maps_fence_positions_to_the_markdown_file() {
    assert_duplicate_key("# T\n\n```yaml\na: 1\na: 2\n```\n", 5, 1);
}

#[test]
fn lint_reads_front_matter() {
    assert_duplicate_key("---\na: 1\na: 2\n---\n\n# Title\n", 3, 1);
}

#[test]
fn lint_counts_a_bom_in_the_offset() {
    assert_duplicate_key("\u{feff}---\na: 1\na: 2\n---\n", 3, 1);
}

#[test]
fn lint_counts_carriage_returns_in_the_offset() {
    let content = "```yaml\r\na: 1\r\na: 2\r\n```\r\n";
    let dir = TempDir::new().unwrap();
    let (code, found) = lint_json(&dir, content);
    assert_eq!(code, Some(2), "{found:?}");
    assert!(
        places(&found).contains(&("duplicate-key".to_owned(), 3, 1, second(content, "a:"))),
        "{found:?}"
    );
}

#[test]
fn lint_adds_the_stripped_indent_to_the_column() {
    assert_duplicate_key("- item\n\n  ```yaml\n  a: 1\n  a: 2\n  ```\n", 5, 3);
}

#[test]
fn lint_accepts_every_yaml_info_word_and_fence_character() {
    for content in [
        "```yml\na: 1\na: 2\n```\n",
        "```YAML title=x\na: 1\na: 2\n```\n",
        "~~~yaml\na: 1\na: 2\n~~~\n",
        "````yaml\na: 1\na: 2\n````\n",
    ] {
        assert_duplicate_key(content, 3, 1);
    }
}

#[test]
fn lint_processes_a_fence_in_details_after_a_blank_line() {
    assert_duplicate_key(
        "<details>\n\n```yaml\na: 1\na: 2\n```\n\n</details>\n",
        5,
        1,
    );
}

#[test]
fn lint_finds_the_yaml_fence_after_an_unclosed_looking_other_fence() {
    // The second ``` line closes the `text` fence, so the yaml fence is real.
    assert_duplicate_key("```text\nx\n```\n```yaml\na: 1\na: 2\n```\n", 6, 1);
}

#[test]
fn skipped_kinds_are_not_blocks() {
    for content in [
        "Intro\n\n---\nNote: prose here\n---\n",
        "# Title\n\nPara\n\n---\nkey: v\n---\n\nMore\n",
        "---\n---\n",
        "> ```yaml\n> a: 1\n> a: 2\n> ```\n",
        "```yaml\na: 1\na: 2\n",
        "- ```yaml\n  a: 1\n  a: 2\n\ntext\n",
        "````markdown\n```yaml\na: 1\na: 2\n```\n````\n",
        "```text\n```yaml\na: 1\na: 2\n```\n",
        "<!--\n```yaml\na: 1\na: 2\n```\n-->\n",
        "    ```yaml\n    a: 1\n    a: 2\n    ```\n",
        "# Only prose\n\n```json\n{\"a\": 1, \"a\": 2}\n```\n",
    ] {
        assert_no_blocks(content);
    }
}

#[test]
fn lines_that_are_not_closers_stay_in_the_block() {
    // wrong character, shorter, trailing text, indent of four
    for content in [
        "````yaml\na: |\n  x\n~~~~\n",
        "````yaml\na: |\n  x\n```\n",
        "```yaml\na: |\n  x\n``` y\n",
        "```yaml\na: |\n  x\n    ```\n",
    ] {
        assert_no_blocks(content);
    }
}

#[test]
fn document_marker_and_schema_rules_are_off_on_blocks() {
    let dir = TempDir::new().unwrap();
    file(&dir, "s.json", r#"{"type": "array"}"#);
    file(
        &dir,
        ".fast-yaml.yaml",
        "rules:\n  document-start:\n    present: true\n  document-end:\n    present: true\n  schema:\n    path: s.json\n",
    );
    let (code, found) = lint_json(&dir, "```yaml\na: 1\n```\n");
    assert_eq!((code, found.len()), (Some(0), 0), "{found:?}");
}

#[test]
fn a_disable_file_directive_applies_to_its_own_block_only() {
    let content = "```yaml\n# yamllint disable-file\na: 1\na: 2\n```\n\n```yaml\nb: 1\nb: 2\n```\n";
    let dir = TempDir::new().unwrap();
    let (code, found) = lint_json(&dir, content);
    assert_eq!(code, Some(2), "{found:?}");
    assert_eq!(
        places(&found),
        [("duplicate-key".to_owned(), 9, 1, second(content, "b:"))]
    );
}

#[test]
fn max_diagnostics_caps_the_whole_markdown_file() {
    let dir = TempDir::new().unwrap();
    let path = file(
        &dir,
        "doc.md",
        "```yaml\na: 1\na: 2\n```\n\n```yaml\nb: 1\nb: 2\n```\n",
    );
    let output = fy()
        .args([
            "lint",
            "--markdown",
            "--max-diagnostics",
            "1",
            "--format",
            "json",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    // One finding under the cap, then one summary for the rest of the file, not one per block.
    let found = diagnostics(&output);
    let codes: Vec<_> = found.iter().map(|d| d["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["duplicate-key", "diagnostic-limit"], "{found:?}");
}

#[test]
fn a_syntax_error_does_not_stop_the_other_blocks() {
    let dir = TempDir::new().unwrap();
    let path = file(
        &dir,
        "doc.md",
        "```yaml\nk: [1\n```\n\n```yaml\na: 1\na: 2\n```\n",
    );
    let output = fy()
        .args(["lint", "--markdown"])
        .arg(&path)
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!output.status.success(), "{all}");
    assert!(all.contains("duplicate"), "{all}");
    assert!(all.to_lowercase().contains("syntax"), "{all}");
}

#[test]
fn stdin_is_read_as_markdown() {
    let output = fy()
        .args(["lint", "--markdown", "--format", "json"])
        .write_stdin("# T\n\n```yaml\na: 1\na: 2\n```\n")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(places(&diagnostics(&output))[0].1, 5);
}

#[test]
fn upper_case_markdown_extension_is_markdown() {
    let dir = TempDir::new().unwrap();
    let path = file(&dir, "DOC.MD", "# T\n\n```yaml\na: 1\n```\n");
    fy().args(["lint", "--markdown"])
        .arg(&path)
        .assert()
        .success();
}

#[test]
fn discovery_adds_markdown_files_only_with_the_flag() {
    let dir = TempDir::new().unwrap();
    file(&dir, "ok.yaml", "k: 1\n");
    file(&dir, "a.md", "```yaml\na: 1\na: 2\n```\n");
    file(&dir, "b.markdown", "```yaml\nb: 1\nb: 2\n```\n");
    let run = |extra: &[&str]| {
        let output = fy()
            .args(["lint", "--format", "parsable"])
            .args(extra)
            .arg(dir.path())
            .output()
            .unwrap();
        String::from_utf8_lossy_owned(output.stdout)
    };
    let without = run(&[]);
    assert!(
        !without.contains("a.md") && !without.contains("b.markdown"),
        "{without}"
    );
    let with = run(&["--markdown"]);
    assert!(
        with.contains("a.md:3:1") && with.contains("b.markdown:3:1"),
        "{with}"
    );
    let excluded = run(&["--markdown", "--exclude", "**/a.md"]);
    assert!(
        !excluded.contains("a.md:") && excluded.contains("b.markdown:"),
        "{excluded}"
    );
}

#[test]
fn format_rewrites_only_the_blocks() {
    assert_formats(
        "# T\n\nkeep   this\n\n```yaml\na:   1\nb: 2\n```\n\n```text\nc:   3\n```\n",
        "# T\n\nkeep   this\n\n```yaml\na: 1\nb: 2\n```\n\n```text\nc:   3\n```\n",
    );
}

#[test]
fn format_keeps_the_block_indent_crlf_and_bom() {
    assert_formats(
        "- item\n\n  ```yaml\n  a:   1\n  b: 2\n  ```\n",
        "- item\n\n  ```yaml\n  a: 1\n  b: 2\n  ```\n",
    );
    assert_formats(
        "```yaml\r\na:   1\r\nb: 2\r\n```\r\n",
        "```yaml\r\na: 1\r\nb: 2\r\n```\r\n",
    );
    assert_formats("\u{feff}---\na:   1\n---\n", "\u{feff}---\na: 1\n---\n");
}

#[test]
fn format_refuses_output_that_would_close_the_fence() {
    let content = "```yaml\na: |\n      ```\n```\n";
    let dir = TempDir::new().unwrap();
    let (output, after) = format_in_place(&dir, content);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(!stderr.contains("unexpected argument"), "{stderr}");
    assert!(stderr.contains("doc.md"), "{stderr}");
    assert_eq!(after, content);
}

#[test]
fn format_fails_a_file_with_an_unparsable_block_and_names_the_markdown_line() {
    let content = "# T\n\n```yaml\na:   1\n```\n\n```yaml\nk: [1\n```\n";
    let dir = TempDir::new().unwrap();
    let (output, after) = format_in_place(&dir, content);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(!stderr.contains("unexpected argument"), "{stderr}");
    assert!(
        stderr.contains("line 8") || stderr.contains("line 9"),
        "{stderr}"
    );
    assert_eq!(after, content);
}

#[test]
fn fix_and_diff_are_usage_errors_with_markdown() {
    let dir = TempDir::new().unwrap();
    let path: &Path = &file(&dir, "doc.md", "```yaml\na:   1\n```\n");
    for flag in ["--fix", "--diff"] {
        let output = fy()
            .args(["lint", "--markdown", flag])
            .arg(path)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{flag}: {stderr}");
        assert!(!stderr.contains("unexpected argument"), "{stderr}");
        assert!(
            stderr.contains("--markdown") && stderr.contains(flag),
            "{stderr}"
        );
        assert_eq!(fs::read_to_string(path).unwrap(), "```yaml\na:   1\n```\n");
    }
}
