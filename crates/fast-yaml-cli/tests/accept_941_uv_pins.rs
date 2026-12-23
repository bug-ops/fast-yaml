//! Acceptance tests: the version gate rejects a uv pin that differs from the mise lock (#941).
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tempfile::TempDir;

const LOCK: &str = ".config/mise/mise.lock";
const RELEASE: &str = ".github/workflows/release.yml";
const BOOTSTRAP: &str = ".github/workflows/yaml-test-suite-xfail-bootstrap.yml";
const COPIED: [&str; 6] = [
    "Cargo.toml",
    "python/pyproject.toml",
    "nodejs/package.json",
    LOCK,
    RELEASE,
    BOOTSTRAP,
];

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A copy of what the gate reads, with `from` replaced by `to` in `file`.
fn tree(file: &str, from: &str, to: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    for name in COPIED {
        let target = dir.path().join(name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut text = fs::read_to_string(repository().join(name)).unwrap();
        if name == file {
            assert!(text.contains(from), "{name} no longer holds {from:?}");
            text = text.replacen(from, to, 1);
        }
        fs::write(target, text).unwrap();
    }
    dir
}

fn check(dir: &TempDir) -> (bool, String) {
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
fn assert_rejected(file: &str, from: &str, to: &str) {
    let (passed, stderr) = check(&tree(file, from, to));
    assert!(!passed, "{file}: {from:?} -> {to:?} passed");
    assert!(stderr.contains("uv"), "{stderr}");
}

/// The uv version the lock pins.
fn locked() -> String {
    let lock = fs::read_to_string(repository().join(LOCK)).unwrap();
    let (_, table) = lock.split_once("[[tools.uv]]\nversion = \"").unwrap();
    table.split_once('"').unwrap().0.to_owned()
}

/// Guard: passes before the change.
#[test]
fn the_current_tree_passes() {
    let (passed, stderr) = check(&tree("", "", ""));
    assert!(passed, "{stderr}");
}

#[test]
fn a_release_workflow_on_another_uv_is_rejected() {
    let from = format!("UV_VERSION: \"{}\"", locked());
    assert_rejected(RELEASE, &from, "UV_VERSION: \"0.0.1\"");
}

#[test]
fn a_bootstrap_workflow_on_another_uv_is_rejected() {
    let from = format!("version: \"{}\"", locked());
    assert_rejected(BOOTSTRAP, &from, "version: \"0.0.1\"");
}

#[test]
fn a_lock_on_another_uv_is_rejected() {
    let from = format!("[[tools.uv]]\nversion = \"{}\"", locked());
    assert_rejected(LOCK, &from, "[[tools.uv]]\nversion = \"0.0.1\"");
}
