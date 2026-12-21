//! The per-file budget of a discovered-config schema leaves real schemas alone (#832).

use assert_cmd::{Command, cargo_bin_cmd};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;

/// The `schema` diagnostics of `data` against a discovered `schema`, within a time bound.
fn discovered(schema: &str, data: &str) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("s.json"), schema).unwrap();
    fs::write(dir.path().join("d.yaml"), data).unwrap();
    fs::write(
        dir.path().join(".fast-yaml.yaml"),
        "rules:\n  schema:\n    path: s.json\n",
    )
    .unwrap();
    let mut cmd: Command = cargo_bin_cmd!("fy");
    let output = cmd
        .current_dir(dir.path())
        .args(["lint", "--format", "parsable", "d.yaml"])
        .timeout(Duration::from_secs(60))
        .output()
        .unwrap();
    assert!(output.status.code().is_some(), "timed out");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|line| line.ends_with("(schema)"))
        .map(str::to_owned)
        .collect()
}

#[track_caller]
fn assert_listing_refused(schema: &str, data: &str) {
    let found = discovered(schema, data);
    let [only] = found.as_slice() else {
        panic!("{} diagnostics, first: {:?}", found.len(), found.first());
    };
    assert!(
        only.contains("d.yaml:1:1")
            && only.contains("does not match the schema, and listing why needs more than 2000000"),
        "{only}"
    );
}

#[track_caller]
fn assert_errors_too_large(schema: &str, data: &str) {
    let found = discovered(schema, data);
    let [only] = found.as_slice() else {
        panic!("{} diagnostics, first: {:?}", found.len(), found.first());
    };
    assert!(
        only.contains("listing why needs more than 1073741824 bytes of errors"),
        "{only}"
    );
}

/// Each failed branch keeps a copy of the value, however few applications there are.
#[test]
fn errors_over_large_values_are_refused() {
    // `maxLength` fails on each value without scanning it, as a `pattern` would be charged for
    let branches: Vec<String> = (0..999)
        .map(|i| format!(r#"{{"maxLength": {i}}}"#))
        .collect();
    let schema = format!(r#"{{"items": {{"anyOf": [{}]}}}}"#, branches.join(","));
    let data = format!("- {}\n", "v".repeat(5000)).repeat(1999);
    assert_errors_too_large(&schema, &data);

    let strings = vec![r#"{"type": "string"}"#; 999].join(",");
    let schema = format!(r#"{{"anyOf": [{strings}]}}"#);
    assert_errors_too_large(&schema, &data);

    let found = discovered(&schema, "- a\n- b\n");
    assert!(
        found.len() == 1 && !found[0].contains("refused"),
        "{found:?}"
    );
}

/// Every failed branch of a combinator is an error held in memory.
#[test]
fn a_failing_combinator_over_the_listing_budget_is_refused() {
    let branches: Vec<String> = (0..1000)
        .map(|i| format!(r#"{{"pattern": "^x{i}$"}}"#))
        .collect();
    let schema = format!(r#"{{"items": {{"anyOf": [{}]}}}}"#, branches.join(","));
    assert_listing_refused(&schema, &"- v\n".repeat(3000));
    assert_eq!(discovered(&schema, &"- x999\n".repeat(3000)), [""; 0]);
}

#[test]
fn each_missing_required_name_is_charged() {
    let names: Vec<String> = (0..3000).map(|i| format!(r#""n{i}""#)).collect();
    let schema = format!(r#"{{"items": {{"required": [{}]}}}}"#, names.join(","));
    assert_listing_refused(&schema, &"- {}\n".repeat(1000));
}

/// A non-string `enum` is scanned with a deep comparison per value.
#[test]
fn the_size_of_a_compared_enum_is_charged() {
    let options: Vec<String> = (0..20_000).map(|i| format!(r#"{{"a": {i}}}"#)).collect();
    let schema = format!(r#"{{"items": {{"enum": [{}]}}}}"#, options.join(","));
    let found = discovered(&schema, &"- {a: -1}\n".repeat(2000));
    let [only] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert!(only.contains("needs more than 50000000"), "{only}");
    assert_eq!(discovered(&schema, "- {a: 7}\n"), [""; 0]);
}

/// Diagnostics of `data` against the vendored `schema`, named by a discovered config or by
/// `--schema`, which is never budgeted.
fn diagnostics(schema: &str, data: &str, discovered: bool) -> String {
    let dir = TempDir::new().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/schema_budget");
    fs::copy(fixtures.join(schema), dir.path().join("s.json")).unwrap();
    fs::write(dir.path().join("d.yaml"), data).unwrap();
    let mut cmd: Command = cargo_bin_cmd!("fy");
    cmd.current_dir(dir.path())
        .args(["lint", "--format", "parsable"]);
    if discovered {
        fs::write(
            dir.path().join(".fast-yaml.yaml"),
            "rules:\n  schema:\n    path: s.json\n",
        )
        .unwrap();
    } else {
        cmd.args(["--schema", "s.json"]);
    }
    let output = cmd.arg("d.yaml").output().unwrap();
    let report = String::from_utf8(output.stdout).unwrap();
    // Paths differ by temporary directory
    report
        .lines()
        .filter(|line| line.ends_with("(schema)"))
        .map(|line| line.split_once("d.yaml:").map_or(line, |(_, rest)| rest))
        .collect::<Vec<_>>()
        .join("\n")
}

#[track_caller]
fn assert_validated_alike(schema: &str, data: &str) {
    let explicit = diagnostics(schema, data, false);
    let discovered = diagnostics(schema, data, true);
    assert_ne!(explicit, "");
    assert_eq!(discovered, explicit);
}

#[test]
fn a_large_github_workflow_is_validated() {
    let mut data = String::from("name: ci\non: [push, pull_request]\njobs:\n");
    for job in 0..300 {
        write!(
            data,
            "  job{job}:\n    runs-on: ubuntu-latest\n    steps:\n"
        )
        .unwrap();
        for step in 0..20 {
            write!(
                data,
                "      - name: step {step}\n        run: make step{step}\n        env:\n          A: '1'\n          B: '2'\n        timeout-minutes: 5\n"
            )
            .unwrap();
        }
    }
    data.push_str("  broken:\n    runs-on: ubuntu-latest\n    steps: none\n");
    assert_validated_alike("github-workflow.json", &data);
}

#[test]
fn a_large_kubernetes_deployment_is_validated() {
    let mut data = String::from(
        "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: big\nspec:\n  replicas: many\n  selector:\n    matchLabels:\n      app: big\n  template:\n    metadata:\n      labels:\n        app: big\n    spec:\n      containers:\n",
    );
    for container in 0..150 {
        write!(
            data,
            "        - name: c{container}\n          image: nginx:1\n          ports:\n            - containerPort: 80\n          resources:\n            limits:\n              cpu: 100m\n              memory: 128Mi\n          env:\n"
        )
        .unwrap();
        for var in 0..40 {
            write!(
                data,
                "            - name: V{var}\n              value: '{var}'\n"
            )
            .unwrap();
        }
    }
    assert_validated_alike("deployment-apps-v1.json", &data);
}
