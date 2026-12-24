//! Acceptance tests: the mise task that CI runs for the Node.js binding also runs the Rust unit
//! tests of its crate (#976).

use std::fs;
use std::path::PathBuf;

/// The lines of the `test:nodejs` task.
fn task() -> String {
    let config = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.config/mise/config.toml");
    fs::read_to_string(config)
        .unwrap()
        .lines()
        .skip_while(|line| *line != r#"[tasks."test:nodejs"]"#)
        .skip(1)
        .take_while(|line| !line.starts_with("[tasks."))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn test_nodejs_task_runs_the_unit_tests_of_the_crate_and_the_binding_tests() {
    let task = task();
    for part in [
        "cargo test -p fast-yaml-nodejs --lib --features test-panic",
        "pnpm test",
    ] {
        assert!(task.contains(part), "no {part:?} in:\n{task}");
    }
}

#[test]
fn test_nodejs_task_denies_warnings_of_the_unit_tests() {
    let task = task();
    assert!(
        task.contains("RUSTFLAGS") && task.contains("-D warnings"),
        "{task}"
    );
}
