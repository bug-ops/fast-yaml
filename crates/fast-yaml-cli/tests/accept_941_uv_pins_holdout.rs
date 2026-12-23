//! Holdout tests: a uv pin that cannot be found exactly once fails the version gate (#941).
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

const RELEASE: &str = ".github/workflows/release.yml";
const BOOTSTRAP: &str = ".github/workflows/yaml-test-suite-xfail-bootstrap.yml";
const COPIED: [&str; 6] = [
    "Cargo.toml",
    "python/pyproject.toml",
    "nodejs/package.json",
    ".config/mise/mise.lock",
    RELEASE,
    BOOTSTRAP,
];

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether the gate passes a copy of the tree with `file` edited.
fn passes(file: &str, edit: impl Fn(&str) -> String) -> bool {
    let dir = TempDir::new().unwrap();
    for name in COPIED {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut text = fs::read_to_string(repository().join(name)).unwrap();
        if name == file {
            let edited = edit(&text);
            assert_ne!(edited, text, "{name} was not edited");
            text = edited;
        }
        fs::write(target, text).unwrap();
    }
    Command::new("bash")
        .arg(repository().join("scripts/release-version.sh"))
        .arg("refs/heads/main")
        .current_dir(dir.path())
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn a_renamed_release_key_is_rejected() {
    assert!(!passes(RELEASE, |text| {
        text.replacen("UV_VERSION: \"", "UV_PINNED: \"", 1)
    }));
}

#[test]
fn a_second_release_pin_is_rejected() {
    assert!(!passes(RELEASE, |text| {
        text.replacen(
            "  UV_VERSION: \"",
            "  UV_VERSION: \"0.0.1\"\n  UV_VERSION: \"",
            1,
        )
    }));
}

#[test]
fn a_bootstrap_workflow_without_a_pin_is_rejected() {
    assert!(!passes(BOOTSTRAP, |text| {
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("version: \""))
            .collect();
        lines.join("\n")
    }));
}
