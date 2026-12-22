//! Acceptance tests: a failed file is named once (#887) and limit failures of `format` say which
//! option raises the limit (#886).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const DEEP: &str = "---\na:\n  b:\n    c: 1\n";
const DEEP_MARKDOWN: &str = "# t\n\n```yaml\na:\n  b:\n    c: 1\n```\n";
const DEPTH_HINT: &str = "raise with --max-depth";
const INPUT_HINT: &str = "raise with --max-input-bytes";

struct Run {
    code: Option<i32>,
    text: String,
}

fn fy(dir: &Path, args: &[&str]) -> Run {
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd.current_dir(dir).args(args).output().unwrap();
    Run {
        code: output.status.code(),
        text: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// The failure names `name` once, however many lines it takes.
#[track_caller]
fn assert_named_once(run: &Run, name: &str) {
    assert_eq!(run.text.matches(name).count(), 1, "{}", run.text);
}

#[cfg(unix)]
#[test]
fn test_format_batch_names_hard_linked_files_once() {
    let dir = TempDir::new().unwrap();
    let tree = dir.path().join("hl");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("one.yaml"), "a:    1\n").unwrap();
    fs::hard_link(tree.join("one.yaml"), tree.join("two.yaml")).unwrap();

    let run = fy(dir.path(), &["format", "-i", "hl"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_named_once(&run, "one.yaml");
    assert_named_once(&run, "two.yaml");
}

#[cfg(unix)]
#[test]
fn test_format_dry_run_names_unreadable_file_once() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    for name in ["locked.yaml", "fine.yaml"] {
        fs::write(dir.path().join(name), "a: 1\n").unwrap();
    }
    let locked = dir.path().join("locked.yaml");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads the file anyway.
    if fs::read(&locked).is_ok() {
        return;
    }

    let run = fy(dir.path(), &["format", "-n", "locked.yaml", "fine.yaml"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_named_once(&run, "locked.yaml");
}

#[test]
fn test_parse_names_directory_once() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("somedir")).unwrap();

    let run = fy(dir.path(), &["parse", "somedir"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_named_once(&run, "somedir");
}

#[test]
fn test_parse_names_missing_file_once() {
    let dir = TempDir::new().unwrap();

    let run = fy(dir.path(), &["parse", "absent.yaml"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_named_once(&run, "absent.yaml");
}

/// Guard: passes before the change. A decode failure does not name its file by itself.
#[test]
fn test_parse_names_utf16_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("wide.yaml"), b"\xff\xfea\0:\0 \x001\0").unwrap();

    let run = fy(dir.path(), &["parse", "wide.yaml"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_named_once(&run, "wide.yaml");
}

#[test]
fn test_format_batch_depth_failure_ends_with_hint() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("x.yaml"), "x:   1\n").unwrap();
    fs::write(dir.path().join("deep.yaml"), DEEP).unwrap();

    let run = fy(
        dir.path(),
        &["format", "--max-depth", "1", "-n", "x.yaml", "deep.yaml"],
    );

    assert_eq!(run.code, Some(1), "{}", run.text);
    let line = run
        .text
        .lines()
        .find(|line| line.contains("nesting depth"))
        .unwrap_or_else(|| panic!("no depth failure: {}", run.text));
    assert!(line.ends_with(&format!("({DEPTH_HINT})")), "{line}");
}

#[test]
fn test_format_markdown_depth_failure_has_hint() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("deep.md"), DEEP_MARKDOWN).unwrap();

    let run = fy(
        dir.path(),
        &["format", "--markdown", "--max-depth", "1", "deep.md"],
    );

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert!(run.text.contains(DEPTH_HINT), "{}", run.text);
}

/// Guard: passes before the change. A limit that cannot be raised has no hint.
#[test]
fn test_format_batch_depth_at_maximum_has_no_hint() {
    let dir = TempDir::new().unwrap();
    let mut deep = String::new();
    for level in 0..600 {
        deep.push_str(&" ".repeat(level));
        deep.push_str("a:\n");
    }
    fs::write(dir.path().join("deep.yaml"), deep).unwrap();
    fs::write(dir.path().join("x.yaml"), "x: 1\n").unwrap();

    let run = fy(
        dir.path(),
        &["format", "--max-depth", "512", "-n", "x.yaml", "deep.yaml"],
    );

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert!(run.text.contains("nesting depth"), "{}", run.text);
    assert!(!run.text.contains("raise with"), "{}", run.text);
}

#[test]
fn test_format_batch_input_size_failure_ends_with_hint() {
    let dir = TempDir::new().unwrap();
    for name in ["a.yaml", "b.yaml"] {
        fs::write(dir.path().join(name), "key: value\n").unwrap();
    }

    let run = fy(
        dir.path(),
        &["format", "--max-input-bytes", "2", "-n", "a.yaml", "b.yaml"],
    );

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_eq!(run.text.matches(INPUT_HINT).count(), 2, "{}", run.text);
}
