#![no_main]

use std::sync::LazyLock;

use fast_yaml_linter::{ConfigFile, Linter};
use libfuzzer_sys::fuzz_target;

static CONFIG_DIR: LazyLock<tempfile::TempDir> =
    LazyLock::new(|| tempfile::tempdir().expect("temporary directory for the config file"));

// The input is a config file, then a NUL byte, then the document linted with it.
fuzz_target!(|input: &str| {
    let (config, document) = input.split_once('\0').unwrap_or((input, input));
    let path = CONFIG_DIR.path().join(".fast-yaml.yaml");
    if std::fs::write(&path, config).is_err() {
        return;
    }
    if let Ok(file) = ConfigFile::load(&path) {
        let (lint_config, _) = file.into_parts();
        let _ = Linter::with_config(lint_config).lint(document);
    }
});
