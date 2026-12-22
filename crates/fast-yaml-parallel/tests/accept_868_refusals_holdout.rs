//! Holdout acceptance test: a link swapped in before the write is a typed refusal (#868).
#![cfg(unix)]

use std::convert::Infallible;
use std::fs;
use std::os::unix::fs::symlink;

use fast_yaml_core::limits::MaxInputBytes;
use fast_yaml_parallel::{
    Error, ErrorKind, HardLinkPolicy, InPlaceTarget, RewriteError, SymlinkPolicy,
};

#[test]
fn test_rewrite_symlink_swapped_in_is_a_typed_write_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.yaml");
    let other = dir.path().join("other.yaml");
    fs::write(&path, "a: 1\n").unwrap();
    fs::write(&other, "keep: 1\n").unwrap();
    let target = InPlaceTarget::new(path.clone(), HardLinkPolicy::Refuse)
        .with_symlinks(SymlinkPolicy::Refuse);

    let done = target.rewrite(MaxInputBytes::DEFAULT, |_| {
        fs::remove_file(&path).unwrap();
        symlink(&other, &path).unwrap();
        Ok::<_, Infallible>(Some("a: 2\n".to_owned()))
    });

    let Err(RewriteError::File(error)) = done else {
        panic!("expected a file error, got {done:?}");
    };
    assert_eq!(error.kind(), ErrorKind::Write);
    assert_eq!(
        error.to_string(),
        format!(
            "failed to write '{}': refused: symbolic link",
            path.display()
        )
    );
    assert!(
        matches!(error, Error::WriteSymlinkRefused { .. }),
        "{error:?}"
    );
    assert_eq!(fs::read_to_string(&other).unwrap(), "keep: 1\n");
}
