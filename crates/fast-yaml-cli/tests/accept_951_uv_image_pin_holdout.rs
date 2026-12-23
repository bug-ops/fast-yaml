//! Holdout tests: a uv image pin that is not exactly one locked, digested image fails the gate
//! (#951).
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

const RELEASE: &str = ".github/workflows/release.yml";
const COPIED: [&str; 6] = [
    "Cargo.toml",
    "python/pyproject.toml",
    "nodejs/package.json",
    ".config/mise/mise.lock",
    RELEASE,
    ".github/workflows/yaml-test-suite-xfail-bootstrap.yml",
];
const IMAGE: &str = "ghcr.io/astral-sh/uv:";

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn locked() -> String {
    let lock = fs::read_to_string(repository().join(".config/mise/mise.lock")).unwrap();
    let (_, table) = lock.split_once("[[tools.uv]]\nversion = \"").unwrap();
    table.split_once('"').unwrap().0.to_owned()
}

/// Whether the gate passes a copy of the tree with the uv image reference replaced by `to`.
fn passes(to: &str) -> bool {
    let dir = TempDir::new().unwrap();
    for name in COPIED {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut text = fs::read_to_string(repository().join(name)).unwrap();
        if name == RELEASE {
            let start = text.find(IMAGE).expect("release.yml names no uv image");
            let end = start + text[start..].find(char::is_whitespace).unwrap();
            text.replace_range(start..end, to);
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

fn pin(tag: &str, hex: usize) -> String {
    format!("{IMAGE}{tag}@sha256:{}", "a".repeat(hex))
}

#[test]
fn test_gate_rejects_a_second_uv_image() {
    let one = pin(&format!("{}-alpine", locked()), 64);
    assert!(!passes(&format!("{one}\n          OTHER: {one}")));
}

#[test]
fn test_gate_rejects_a_truncated_digest() {
    assert!(!passes(&pin(&format!("{}-alpine", locked()), 12)));
}

#[test]
fn test_gate_rejects_the_locked_version_in_another_variant() {
    assert!(!passes(&pin(&format!("{}-debian", locked()), 64)));
}
