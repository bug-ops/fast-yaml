# fast-yaml-parallel

[![Crates.io](https://img.shields.io/crates/v/fast-yaml-parallel)](https://crates.io/crates/fast-yaml-parallel)
[![docs.rs](https://img.shields.io/docsrs/fast-yaml-parallel)](https://docs.rs/fast-yaml-parallel)
[![CI](https://img.shields.io/github/actions/workflow/status/bug-ops/fast-yaml/ci.yml?branch=main)](https://github.com/bug-ops/fast-yaml/actions)
[![MSRV](https://img.shields.io/crates/msrv/fast-yaml-parallel)](https://github.com/bug-ops/fast-yaml)
[![License](https://img.shields.io/crates/l/fast-yaml-parallel)](LICENSE-MIT)

Multi-threaded YAML processing with work-stealing parallelism.

## Features

This crate provides two types of parallelism:

| Type | API | Use Case |
|------|-----|----------|
| **Document-level** | `parse_parallel()` | Parse multi-document YAML streams (single file with `---` separators) |
| **File-level** | `FileProcessor` | Process multiple YAML files in parallel |

## Installation

```toml
[dependencies]
fast-yaml-parallel = "0.9"
```

Or with cargo-add:

```bash
cargo add fast-yaml-parallel
```

> [!IMPORTANT]
> Requires Rust 1.100 or later.

## Usage

### Document-Level Parallelism

Parse a single file containing multiple `---` separated documents:

```rust
use fast_yaml_parallel::parse_parallel;

let yaml = "---\nfoo: 1\n---\nbar: 2\n---\nbaz: 3";
let docs = parse_parallel(yaml)?;
assert_eq!(docs.len(), 3);
# Ok::<(), Box<dyn std::error::Error>>(())
```

With custom configuration:

```rust
use fast_yaml_parallel::{parse_parallel_with_config, Config, WorkerCount, Workers};

let config = Config::new()
    .with_workers(Workers::Fixed(WorkerCount::new(8)?)) // 8 threads
    .with_sequential_threshold(2048);   // Skip parallelism for small inputs

let yaml = "---\nfoo: 1\n---\nbar: 2";
let docs = parse_parallel_with_config(yaml, &config)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

**Known differences from `Parser::parse_all`:** a top-level block scalar with an explicit indentation indicator followed directly by `---` (for example `--- |2\n---\nb: 1\n`) fails in `parse_all` but yields two documents in `parse_parallel`. Top-level block scalars without an indentation indicator agree with `parse_all`, whether the body is unindented (`--- |\nx\n---\nb: 1\n`) or indented.

### File-Level Parallelism

Process multiple YAML files in parallel:

```rust
use std::path::PathBuf;
use fast_yaml_parallel::{BatchResult, Config, FileProcessor, WorkerCount, Workers};

let files = vec![
    PathBuf::from("config1.yaml"),
    PathBuf::from("config2.yaml"),
    PathBuf::from("config3.yaml"),
];

// Parse all files
let result: BatchResult = FileProcessor::new().parse_files(&files);
println!("Processed {} files, {} failed", result.total(), result.failed());

// With custom configuration
let config = Config::new().with_workers(Workers::Fixed(WorkerCount::new(4)?));
let processor = FileProcessor::with_config(config);
let result = processor.parse_files(&files);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Format files in place (`CommentPolicy::Keep`, the default, writes comments back and fails a file with a comment that has no place in the output; `CommentPolicy::Strip` drops them):

```rust
use std::path::PathBuf;
use fast_yaml_parallel::{CommentPolicy, FileProcessor, HardLinkPolicy, InPlaceTarget};
use fast_yaml_core::emitter::EmitterConfig;
use fast_yaml_core::limits::Indent;

let files = vec![InPlaceTarget::new(PathBuf::from("config.yaml"), HardLinkPolicy::WriteInPlace)];
let emitter_config = EmitterConfig::new()
    .with_indent(Indent::new(2)?);

let processor = FileProcessor::new();
let result = processor.format_in_place(&files, &emitter_config, CommentPolicy::Keep);

println!("Changed {} files", result.changed());
# Ok::<(), Box<dyn std::error::Error>>(())
```

A read-only target is refused. `InPlaceTarget::with_base_dir(BaseDir::new(dir)?)` confines a target to a directory (the checks are stat-based, so a concurrent directory swap is not stopped). `HardLinkPolicy` decides about hard links, and a target that is a symlink is followed unless `InPlaceTarget::with_symlinks(SymlinkPolicy::Refuse)` says otherwise.

`check_format(&paths, &emitter_config, CommentPolicy::Keep)` takes the same arguments without writing and reports in `changed()` how many files would change.

### Convenience Function

Quick file processing without creating a processor:

```rust
use std::path::PathBuf;
use fast_yaml_parallel::process_files;

let files = vec![PathBuf::from("config.yaml")];
let result = process_files(&files);
assert!(result.is_success());
```

## YAML in Markdown

The `markdown` feature (off by default) adds the `markdown` module, which finds the YAML front matter and `yaml`/`yml` fences of a Markdown file and formats them in place. It also adds the `Error::Markdown` variant.

```toml
fast-yaml-parallel = { version = "0.9", features = ["markdown"] }
```

## Configuration

| Option | Default | Description |
|--------|---------|-------------|
| `workers` | Auto (CPU cores) | Number of worker threads. `Workers::Auto`, `Workers::Sequential` or `Workers::Fixed(WorkerCount)` (1..=128) |
| `max_input_bytes` | 100 MiB | Maximum input size (DoS protection); files are checked before being read |
| `parse_limits.max_documents` | 100 000 | Maximum documents per input (DoS protection); set through `with_parse_limits`, checked before parsing |
| `sequential_threshold` | 4 KiB | Skip parallelism for document-level parsing (`parse_parallel`) of inputs smaller than this; the file processor ignores it |

### Configuration Example

```rust
use fast_yaml_core::limits::ParseLimits;
use fast_yaml_parallel::{Config, MaxDocuments, MaxInputBytes, WorkerCount, Workers};

let config = Config::new()
    .with_workers(Workers::Fixed(WorkerCount::new(8)?)) // 8 threads
    .with_max_input_bytes(MaxInputBytes::new(50 * 1024 * 1024)?) // 50 MiB max
    .with_parse_limits(ParseLimits {
        max_documents: MaxDocuments::new(1_000)?,                // 1000 documents max
        ..ParseLimits::default()
    })
    .with_sequential_threshold(8192);   // 8 KiB sequential threshold
```

## Result Types

### BatchResult

Aggregated result from file processing:

```rust
impl BatchResult {
    pub fn total(&self) -> usize;      // unchanged + changed + failed
    pub fn succeeded(&self) -> usize;  // unchanged + changed
    pub fn changed(&self) -> usize;    // Files modified (would change, for check_format)
    pub fn unchanged(&self) -> usize;
    pub fn failed(&self) -> usize;     // errors().len()
    pub fn duration(&self) -> Duration; // Processing time
    pub fn errors(&self) -> &[(PathBuf, Error)]; // Error details
    pub fn is_success(&self) -> bool;
    pub fn files_per_second(&self) -> f64;
}
```

### FileOutcome

Outcome for individual file:

```rust
pub enum FileOutcome {
    Success { duration: Duration },
    Changed { duration: Duration },
    Unchanged { duration: Duration },
    Error { error: Error, duration: Duration },
}
```

### ErrorKind

`Error::kind()` returns a coarse `ErrorKind` (`Io`, `Decode`, `Parse`, `Limit`, `Format`, `EmptyDocument`, `Comments`, `Write`, `ThreadPool`), classified by the underlying cause; the bindings report it next to the message.

## Performance

Expected speedup on multi-core systems:

| Cores | Document-Level | File-Level |
|-------|----------------|------------|
| 4 | 3-3.5x | 3-4x |
| 8 | 6-6.5x | 6-8x |
| 16 | 10-12x | 12-15x |

> [!TIP]
> Run benchmarks with `cargo bench -p fast-yaml-parallel` to measure on your hardware.

## Related Crates

This crate is part of the [fast-yaml](https://github.com/bug-ops/fast-yaml) workspace:

- `fast-yaml-core` — Core YAML 1.2.2 parser and emitter
- `fast-yaml-linter` — YAML linting with rich diagnostics

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT License](LICENSE-MIT) at your option.
