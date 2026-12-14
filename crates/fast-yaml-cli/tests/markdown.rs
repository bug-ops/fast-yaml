//! Diagnostics of Markdown blocks beyond the acceptance tests.

#![cfg(feature = "linter")]

use std::fs;
use std::path::Path;
use std::process::Output;

use assert_cmd::cargo_bin_cmd;
use tempfile::TempDir;

/// A duplicate key on file line 5, behind a list indent of two.
const DUPLICATE: &str = "- item\n\n  ```yaml\n  a: 1\n  a: 2\n  ```\n";

fn fy(dir: &Path, args: &[&str]) -> Output {
    cargo_bin_cmd!("fy")
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap()
}

/// The names of the files a parsable lint report of `dir` mentions.
fn reported(dir: &Path, args: &[&str]) -> Vec<&'static str> {
    let lint = ["lint", "--markdown", "--format", "parsable"];
    let output = fy(dir, &[&lint[..], args, &["."]].concat());
    let report = String::from_utf8_lossy(&output.stdout);
    ["a.md", "b.markdown", "c.yaml", "d.cfg"]
        .into_iter()
        .filter(|name| report.contains(&format!("{name}:")))
        .collect()
}

fn selection_dir() -> TempDir {
    let dir = TempDir::new().unwrap();
    for name in ["a.md", "b.markdown"] {
        fs::write(dir.path().join(name), DUPLICATE).unwrap();
    }
    for name in ["c.yaml", "d.cfg"] {
        fs::write(dir.path().join(name), "a: 1\na: 2\n").unwrap();
    }
    dir
}

#[test]
fn line_numbers_inside_messages_are_file_lines() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("doc.md");
    fs::write(
        &path,
        "# T\n\n```yaml\na: &x 1\na: &x 2\n```\n\n```yaml\nc: 1\nb: 1\n```\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "rules:\n  key-ordering:\n    enabled: true\n",
    )
    .unwrap();

    for files in [1, 4] {
        let paths = vec![&path; files];
        let output = cargo_bin_cmd!("fy")
            .current_dir(dir.path())
            .args(["lint", "--markdown", "--format", "parsable", "--jobs", "2"])
            .args(paths)
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        for expected in [
            "duplicate key 'a' (first defined at line 4)",
            "(first defined at line 4) (invalid-anchor)",
            "should be ordered before 'c' (line 9)",
        ] {
            assert!(report.contains(expected), "{expected}: {report}");
        }
    }
}

#[test]
fn format_errors_name_positions_of_the_markdown_file() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("doc.md");
    fs::write(
        &path,
        "# T\n\n- item\n\n  ```yaml\n  a: 1\n  k: [1\n  ```\n",
    )
    .unwrap();

    for files in [1, 4] {
        let paths = vec![&path; files];
        let output = cargo_bin_cmd!("fy")
            .args(["format", "--markdown", "--dry-run", "--jobs", "2"])
            .args(paths)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(stderr.contains("at line 8, column 1"), "{stderr}");
    }
}

#[test]
fn sarif_and_github_reports_carry_markdown_positions() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.md"), DUPLICATE).unwrap();
    fs::write(dir.path().join("b.md"), DUPLICATE).unwrap();

    for files in [&["a.md"][..], &["a.md", "b.md"]] {
        let lint = ["lint", "--markdown", "--format"];

        let sarif = fy(dir.path(), &[&lint[..], &["sarif"], files].concat());
        assert_eq!(sarif.status.code(), Some(2));
        let log: serde_json::Value = serde_json::from_slice(&sarif.stdout).unwrap();
        let results = log["runs"][0]["results"].as_array().unwrap();
        assert_eq!(results.len(), files.len(), "{results:?}");
        for (result, name) in results.iter().zip(files) {
            let at = &result["locations"][0]["physicalLocation"];
            assert!(
                at["artifactLocation"]["uri"]
                    .as_str()
                    .unwrap()
                    .ends_with(name)
            );
            assert_eq!(at["region"]["startLine"], 5, "{at}");
            assert_eq!(at["region"]["startColumn"], 3, "{at}");
        }

        let github = fy(dir.path(), &[&lint[..], &["github"], files].concat());
        assert_eq!(github.status.code(), Some(2));
        let report = String::from_utf8_lossy(&github.stdout);
        let lines: Vec<_> = report
            .lines()
            .filter(|l| l.starts_with("::error "))
            .collect();
        assert_eq!(lines.len(), files.len(), "{report}");
        for (line, name) in lines.iter().zip(files) {
            assert!(line.contains(&format!("{name},line=5,")), "{line}");
            assert!(line.contains("col=3"), "{line}");
        }
    }
}

#[test]
fn format_handles_several_markdown_files_in_one_run() {
    let dir = TempDir::new().unwrap();
    let names = ["a.md", "b.md", "c.markdown", "d.md"];
    for name in names {
        let content = format!("# {name}\n\nkeep   this\n\n```yaml\nk:   1\n```\n");
        fs::write(dir.path().join(name), content).unwrap();
    }
    fs::write(dir.path().join("e.yaml"), "k:   1\n").unwrap();

    let preview = fy(dir.path(), &["format", "--markdown", "--dry-run", "."]);
    assert_eq!(preview.status.code(), Some(5));

    let written = fy(dir.path(), &["format", "--markdown", "--in-place", "."]);
    assert!(written.status.success());
    for name in names {
        assert_eq!(
            fs::read_to_string(dir.path().join(name)).unwrap(),
            format!("# {name}\n\nkeep   this\n\n```yaml\nk: 1\n```\n")
        );
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("e.yaml")).unwrap(),
        "k: 1\n"
    );

    let again = fy(dir.path(), &["format", "--markdown", "--dry-run", "."]);
    assert!(again.status.success());
}

#[test]
fn include_names_exactly_the_files_of_a_markdown_run() {
    let dir = selection_dir();

    assert_eq!(reported(dir.path(), &[]), ["a.md", "b.markdown", "c.yaml"]);
    assert_eq!(reported(dir.path(), &["--include", "*.md"]), ["a.md"]);
    assert_eq!(
        reported(
            dir.path(),
            &["--include", "*.yaml", "--include", "*.markdown"]
        ),
        ["b.markdown", "c.yaml"]
    );
}

#[test]
fn markdown_files_are_selected_besides_yaml_files() {
    let dir = selection_dir();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "yaml-files:\n  - '*.cfg'\n",
    )
    .unwrap();

    assert_eq!(reported(dir.path(), &[]), ["a.md", "b.markdown", "d.cfg"]);
}
