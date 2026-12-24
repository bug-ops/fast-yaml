//! The heap that loading a schema of several files takes, when it compiles and when it fails.
//!
//! A test binary of its own: the allocator counts the whole process, so its tests take turns.
#![cfg(feature = "schema")]

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use fast_yaml_linter::{Schema, SchemaFile};
use jsonschema::{Retrieve, Uri};
use peak_alloc::PeakAlloc;
use serde_json::{Value, json};

#[global_allocator]
static PEAK: PeakAlloc = PeakAlloc;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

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
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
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

/// A failing load holds a file of several URIs once, and reads a trusted schema's files no
/// further than it takes to tell that they are over the cap on reading them again.
#[test]
fn a_failing_load_does_not_hold_all_it_refers_to() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    // 1.5 MB, three of which are over the 4 MiB cap
    let annotated = json!({"examples": vec![0; 750_000]}).to_string();
    for i in 0..8 {
        fs::write(dir.path().join(format!("{i}.json")), &annotated).unwrap();
    }
    let one = peak_of(|| serde_json::from_str::<Value>(&annotated).unwrap());
    // The malformed reference stops the first build before it reads anything
    let failing = |name: &str, refs: Vec<String>| {
        let refs: Vec<Value> = std::iter::once("http://[z".to_owned())
            .chain(refs)
            .map(|target| json!({"$ref": target}))
            .collect();
        let path = dir.path().join(name);
        fs::write(&path, json!({"allOf": refs}).to_string()).unwrap();
        path
    };

    let queried = failing("q.json", (0..8).map(|i| format!("0.json?{i}")).collect());
    let discovered = SchemaFile::new(queried).confined_to(dir.path());
    let peak = peak_of(|| discovered.load().map(drop).unwrap_err());
    assert!(peak < one * 4, "one file under 8 URIs: {peak}, one: {one}");

    let distinct = failing("d.json", (0..8).map(|i| format!("{i}.json")).collect());
    let peak = peak_of(|| Schema::load(&distinct).map(drop).unwrap_err());
    assert!(peak < one * 5, "8 files: {peak}, one: {one}");
}
