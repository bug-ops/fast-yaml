//! The heap that loading a schema of several files takes beyond what compiling it does.
//!
//! A test binary of its own: the allocator counts the whole process.
#![cfg(feature = "schema")]

use std::fs;
use std::path::PathBuf;

use fast_yaml_linter::Schema;
use jsonschema::{Retrieve, Uri};
use peak_alloc::PeakAlloc;
use serde_json::{Value, json};

#[global_allocator]
static PEAK: PeakAlloc = PeakAlloc;

/// Serves the files of one directory, as the loader does, and keeps nothing of them.
struct Directory(PathBuf);

impl Retrieve for Directory {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let name = uri.path().as_str().rsplit('/').next().unwrap_or_default();
        Ok(serde_json::from_slice(&fs::read(self.0.join(name))?)?)
    }
}

/// Peak heap growth of `run`, whose result is dropped after the measurement.
fn peak_of<T>(run: impl FnOnce() -> T) -> usize {
    PEAK.reset_peak_usage();
    let before = PEAK.current_usage();
    drop(run());
    PEAK.peak_usage().saturating_sub(before)
}

#[test]
fn loading_holds_the_referenced_files_no_more_than_once() {
    let dir = tempfile::tempdir().unwrap();
    // Annotations, so that the files take far more than the validator built from them
    let annotated = json!({"examples": vec![0; 250_000]}).to_string();
    let refs: Vec<Value> = (0..4)
        .map(|i| json!({"$ref": format!("{i}.json")}))
        .collect();
    for i in 0..4 {
        fs::write(dir.path().join(format!("{i}.json")), &annotated).unwrap();
    }
    let root = json!({"allOf": refs});
    let path = dir.path().join("s.json");
    fs::write(&path, root.to_string()).unwrap();

    let compiled = peak_of(|| {
        jsonschema::options()
            .with_base_uri("file:///d/s.json")
            .with_retriever(Directory(dir.path().to_owned()))
            .build(&root)
            .unwrap()
    });
    let loaded = peak_of(|| Schema::load(&path).unwrap());
    assert!(
        loaded * 4 <= compiled * 5,
        "loading peaks at {loaded}, compiling at {compiled}"
    );
}
