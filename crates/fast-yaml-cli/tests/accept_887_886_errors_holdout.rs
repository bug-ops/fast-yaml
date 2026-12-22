//! Holdout acceptance tests: single read failures (#887) and Markdown batch hints (#886).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const DEEP_MARKDOWN: &str = "# t\n\n```yaml\na:\n  b:\n    c: 1\n```\n";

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

#[cfg(unix)]
#[test]
fn test_parse_names_unreadable_file_once() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let locked = dir.path().join("locked.yaml");
    fs::write(&locked, "a: 1\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads the file anyway.
    if fs::read(&locked).is_ok() {
        return;
    }

    let run = fy(dir.path(), &["parse", "locked.yaml"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_eq!(run.text.matches("locked.yaml").count(), 1, "{}", run.text);
}

/// Guard: passes before the change. An input above the limit is still named.
#[test]
fn test_parse_names_oversized_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("big.yaml"), "key: value\n").unwrap();

    let run = fy(dir.path(), &["parse", "--max-input-bytes", "2", "big.yaml"]);

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_eq!(run.text.matches("big.yaml").count(), 1, "{}", run.text);
}

#[test]
fn test_format_markdown_batch_depth_failures_have_hint() {
    let dir = TempDir::new().unwrap();
    for name in ["a.md", "b.md"] {
        fs::write(dir.path().join(name), DEEP_MARKDOWN).unwrap();
    }

    let run = fy(
        dir.path(),
        &[
            "format",
            "--markdown",
            "--max-depth",
            "1",
            "-n",
            "a.md",
            "b.md",
        ],
    );

    assert_eq!(run.code, Some(1), "{}", run.text);
    assert_eq!(
        run.text.matches("(raise with --max-depth)").count(),
        2,
        "{}",
        run.text
    );
}
