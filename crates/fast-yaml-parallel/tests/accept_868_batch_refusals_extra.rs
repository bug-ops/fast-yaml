//! Holdout acceptance tests: typed refusals of a batch in-place format (#868).
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;

use fast_yaml_core::emitter::EmitterConfig;
use fast_yaml_parallel::{
    CommentPolicy, Error, ErrorKind, FileProcessor, HardLinkPolicy, InPlaceTarget, SymlinkPolicy,
};

#[test]
fn test_format_in_place_reports_each_refusal_by_variant() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.yaml");
    let link = dir.path().join("link.yaml");
    let shared = dir.path().join("shared.yaml");
    fs::write(&real, "a:    1\n").unwrap();
    symlink(&real, &link).unwrap();
    fs::write(&shared, "b:    2\n").unwrap();
    fs::hard_link(&shared, dir.path().join("second.yaml")).unwrap();
    fs::hard_link(&shared, dir.path().join("third.yaml")).unwrap();

    let targets = [
        InPlaceTarget::new(link.clone(), HardLinkPolicy::Refuse)
            .with_symlinks(SymlinkPolicy::Refuse),
        InPlaceTarget::new(shared.clone(), HardLinkPolicy::Refuse),
    ];
    let batch = FileProcessor::new().format_in_place(
        &targets,
        &EmitterConfig::default(),
        CommentPolicy::default(),
    );

    assert_eq!(batch.errors().len(), 2, "{:?}", batch.errors());
    for (path, error) in batch.errors() {
        match error {
            Error::ReadSymlinkRefused { path: refused } => {
                assert_eq!((path, refused), (&link, &link));
                assert_eq!(error.kind(), ErrorKind::Io);
            }
            Error::HardLinkRefused {
                path: refused,
                source,
            } => {
                assert_eq!((path, refused), (&shared, &shared));
                assert_eq!(source.links(), 3);
                assert_eq!(error.kind(), ErrorKind::Write);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(fs::read_to_string(&real).unwrap(), "a:    1\n");
    assert_eq!(fs::read_to_string(&shared).unwrap(), "b:    2\n");
}
