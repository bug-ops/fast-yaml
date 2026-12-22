//! Acceptance tests of #900 (a read failure is reported once by `lint --fix`) and #901
//! (`lint --diff` and `lint --markdown` name the option that raises an exceeded limit).

use assert_cmd::cargo_bin_cmd;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Three levels of block nesting, over `--max-depth 1`.
const DEEP: &str = "a:\n  b:\n    c:    1\n";
/// One level of nesting with a fixable diagnostic.
const FLAT: &str = "x:   1\n";

fn write(dir: &TempDir, name: &str, content: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, content).unwrap();
    path
}

fn run(args: &[&str], paths: &[&Path]) -> (Option<i32>, String, String) {
    let output = cargo_bin_cmd!("fy")
        .args(["lint", "--no-config"])
        .args(args)
        .args(paths)
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8_lossy_owned(output.stdout),
        String::from_utf8_lossy_owned(output.stderr),
    )
}

#[test]
fn batch_diff_hints_at_the_option_for_a_parse_limit() {
    let dir = TempDir::new().unwrap();
    let flat = write(&dir, "x.yaml", FLAT);
    let deep = write(&dir, "deep.yaml", DEEP);
    let (code, stdout, stderr) = run(&["--diff", "--max-depth", "1"], &[&flat, &deep]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stdout.contains("+x: 1"), "{stdout}");
    assert!(stderr.contains("(raise with --max-depth)"), "{stderr}");
}

#[test]
fn batch_diff_hints_at_the_option_for_an_oversized_file() {
    let dir = TempDir::new().unwrap();
    let flat = write(&dir, "x.yaml", FLAT);
    let large = write(&dir, "large.yaml", &"k: v\n".repeat(20));
    let (code, _, stderr) = run(&["--diff", "--max-input-bytes", "16"], &[&flat, &large]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("(raise with --max-input-bytes"), "{stderr}");
}

#[test]
fn batch_diff_hints_at_the_option_for_a_node_limit() {
    let dir = TempDir::new().unwrap();
    let flat = write(&dir, "x.yaml", FLAT);
    let other = write(&dir, "y.yaml", "a: 1\nb: 2\nc: 3\n");
    let (code, _, stderr) = run(&["--diff", "--max-lint-nodes", "4"], &[&flat, &other]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("(raise with --max-lint-nodes)"), "{stderr}");
}

#[test]
fn markdown_diagnostic_of_a_limit_hints_at_the_option() {
    let dir = TempDir::new().unwrap();
    let deep = write(&dir, "deep.md", &format!("# t\n\n```yaml\n{DEEP}```\n"));
    let other = write(&dir, "other.md", "```yaml\nx: 1\n```\n");
    for format in ["text", "json", "sarif", "github"] {
        let args = ["--markdown", "--max-depth", "1", "--format", format];
        for paths in [&[deep.as_path()][..], &[deep.as_path(), other.as_path()]] {
            let (code, stdout, stderr) = run(&args, paths);
            assert_eq!(code, Some(2), "{format}: {stderr}");
            assert!(
                stdout.contains("(raise with --max-depth)"),
                "{format} {paths:?}: {stdout}"
            );
        }
    }
}

#[test]
fn markdown_diagnostic_of_a_syntax_error_has_no_hint() {
    let dir = TempDir::new().unwrap();
    let broken = write(&dir, "broken.md", "```yaml\na: [\n```\n");
    let (code, stdout, _) = run(&["--markdown"], &[&broken]);
    assert_eq!(code, Some(2), "{stdout}");
    assert!(!stdout.contains("raise with"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn fix_reports_an_unreadable_file_once() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let unreadable = write(&dir, "np.yaml", "a: 1\n");
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    // A privileged user reads the file whatever its mode says
    if fs::read(&unreadable).is_ok() {
        return;
    }
    let flat = write(&dir, "x.yaml", FLAT);
    let empty = write(&dir, "empty.yaml", "");

    // The lint run decides the exit code, as it does without --fix
    let batch = [unreadable.as_path(), flat.as_path(), empty.as_path()];
    for (paths, expected) in [(&batch[..], 2), (&batch[..1], 1)] {
        let (code, _, stderr) = run(&["--fix"], paths);
        assert_eq!(code, Some(expected), "{paths:?}: {stderr}");
        assert_eq!(stderr.matches("np.yaml").count(), 1, "{paths:?}: {stderr}");
    }
    assert_eq!(fs::read_to_string(&flat).unwrap(), "x: 1\n");
}
