//! Acceptance tests: the version gate holds the uv image of the musl smoke test to the mise lock
//! (#951).
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

const LOCK: &str = ".config/mise/mise.lock";
const RELEASE: &str = ".github/workflows/release.yml";
const COPIED: [&str; 6] = [
    "Cargo.toml",
    "python/pyproject.toml",
    "nodejs/package.json",
    LOCK,
    RELEASE,
    ".github/workflows/yaml-test-suite-xfail-bootstrap.yml",
];
const IMAGE: &str = "ghcr.io/astral-sh/uv:";

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(name: &str) -> String {
    fs::read_to_string(repository().join(name)).unwrap()
}

/// The uv version the lock pins.
fn locked() -> String {
    let lock = read(LOCK);
    let (_, table) = lock.split_once("[[tools.uv]]\nversion = \"").unwrap();
    table.split_once('"').unwrap().0.to_owned()
}

/// The image reference the release workflow names, without its registry and repository.
fn pinned() -> String {
    let release = read(RELEASE);
    let (_, rest) = release
        .split_once(IMAGE)
        .expect("release.yml names no uv image");
    rest.split_whitespace().next().unwrap().to_owned()
}

fn digest() -> String {
    format!("sha256:{}", "a".repeat(64))
}

/// Whether the gate passes a copy of the tree with the uv image reference replaced by `to`,
/// and what it says.
fn check(to: &str) -> (bool, String) {
    let dir = TempDir::new().unwrap();
    let from = format!("{IMAGE}{}", pinned());
    for name in COPIED {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut text = read(name);
        if name == RELEASE {
            text = text.replacen(&from, to, 1);
        }
        fs::write(target, text).unwrap();
    }
    let output = Command::new("bash")
        .arg(repository().join("scripts/release-version.sh"))
        .arg("refs/heads/main")
        .current_dir(dir.path())
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[track_caller]
fn assert_rejected(to: &str) {
    let (passed, stderr) = check(to);
    assert!(!passed, "{to:?} passed");
    assert!(stderr.contains("uv"), "{stderr}");
}

#[test]
fn test_release_workflow_pins_the_uv_image_to_the_locked_version_and_a_digest() {
    let expected = format!("{}-alpine@sha256:", locked());
    assert!(pinned().starts_with(&expected), "{}", pinned());
}

/// Guard: passes before the change.
#[test]
fn test_gate_passes_the_locked_version_with_any_digest() {
    let (passed, stderr) = check(&format!("{IMAGE}{}-alpine@{}", locked(), digest()));
    assert!(passed, "{stderr}");
}

#[test]
fn test_gate_rejects_an_image_of_another_uv() {
    assert_rejected(&format!("{IMAGE}0.0.1-alpine@{}", digest()));
}

#[test]
fn test_gate_rejects_an_image_without_a_digest() {
    assert_rejected(&format!("{IMAGE}{}-alpine", locked()));
}

#[test]
fn test_gate_rejects_a_workflow_without_the_uv_image() {
    assert_rejected("alpine:3");
}
