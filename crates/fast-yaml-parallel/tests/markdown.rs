//! Batch formatting of Markdown files with embedded YAML.

#![cfg(feature = "markdown")]

use std::fs;

use fast_yaml_core::emitter::EmitterConfig;
use fast_yaml_parallel::markdown::{MarkdownFiles, embedded_yaml, format_embedded};
use fast_yaml_parallel::{
    CommentPolicy, Config, ErrorKind, FileProcessor, HardLinkPolicy, InPlaceTarget,
};
use tempfile::TempDir;

#[test]
fn the_processor_formats_only_the_blocks_of_markdown_files() {
    let dir = TempDir::new().unwrap();
    let good = dir.path().join("good.md");
    let bad = dir.path().join("bad.md");
    fs::write(&good, "# T\n\n```yaml\na:   1\n```\n\nb:   2\n").unwrap();
    fs::write(&bad, "```yaml\nk: [1\n```\n").unwrap();
    let targets =
        [&good, &bad].map(|path| InPlaceTarget::new(path.clone(), HardLinkPolicy::Refuse));

    let processor =
        FileProcessor::with_config(Config::new().with_markdown(MarkdownFiles::Embedded));
    let result = processor.format_in_place(&targets, &EmitterConfig::new(), CommentPolicy::Keep);

    assert_eq!(result.changed(), 1);
    assert_eq!(
        fs::read_to_string(&good).unwrap(),
        "# T\n\n```yaml\na: 1\n```\n\nb:   2\n"
    );
    let kinds: Vec<_> = result
        .errors()
        .iter()
        .map(|(_, error)| error.kind())
        .collect();
    assert_eq!(kinds, [ErrorKind::Parse]);
}

/// A quadratic walk over the blocks takes minutes here; a linear one takes well under a second.
#[test]
fn many_blocks_are_processed_in_linear_time() {
    let markdown = "```yaml\na: 1\n```\n\n".repeat(20_000);
    let started = std::time::Instant::now();

    assert_eq!(embedded_yaml(&markdown).len(), 20_000);
    let formatted = format_embedded(&markdown, |text| {
        Ok::<_, std::convert::Infallible>(text.to_owned())
    })
    .unwrap();

    assert_eq!(formatted, markdown);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
