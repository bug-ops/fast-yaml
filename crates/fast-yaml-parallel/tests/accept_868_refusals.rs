//! Acceptance tests: refused writes are typed variants of an exhaustive error enum (#868).
#![cfg(unix)]

use std::convert::Infallible;
use std::fs;
use std::os::unix::fs::symlink;

use fast_yaml_core::emitter::EmitterConfig;
use fast_yaml_core::limits::MaxInputBytes;
use fast_yaml_core::{EmitError, ParseError};
use fast_yaml_parallel::{
    CommentPolicy, Error, ErrorKind, FileProcessor, HardLinkPolicy, InPlaceTarget, RewriteError,
    SymlinkPolicy,
};

fn rewrite(target: &InPlaceTarget) -> Error {
    let done = target.rewrite(MaxInputBytes::DEFAULT, |_| {
        Ok::<_, Infallible>(Some("a: 2\n".to_owned()))
    });
    match done {
        Err(RewriteError::File(error)) => error,
        other => panic!("expected a file error, got {other:?}"),
    }
}

#[test]
fn test_rewrite_hard_link_is_a_typed_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.yaml");
    fs::write(&path, "a: 1\n").unwrap();
    fs::hard_link(&path, dir.path().join("b.yaml")).unwrap();

    let error = rewrite(&InPlaceTarget::new(path.clone(), HardLinkPolicy::Refuse));

    assert_eq!(error.kind(), ErrorKind::Write);
    assert_eq!(
        error.to_string(),
        format!(
            "failed to write '{}': refused to write through 2 hard links",
            path.display()
        )
    );
    let Error::HardLinkRefused {
        path: refused,
        source,
    } = error
    else {
        panic!("expected HardLinkRefused, got {error:?}");
    };
    assert_eq!((refused, source.links()), (path.clone(), 2));
    assert_eq!(fs::read_to_string(&path).unwrap(), "a: 1\n");
}

#[test]
fn test_rewrite_symlink_is_a_typed_read_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.yaml");
    let link = dir.path().join("link.yaml");
    fs::write(&real, "a: 1\n").unwrap();
    symlink(&real, &link).unwrap();

    let target = InPlaceTarget::new(link.clone(), HardLinkPolicy::Refuse)
        .with_symlinks(SymlinkPolicy::Refuse);
    let error = rewrite(&target);

    assert_eq!(error.kind(), ErrorKind::Io);
    assert_eq!(
        error.to_string(),
        format!(
            "failed to read '{}': refused: symbolic link",
            link.display()
        )
    );
    assert!(
        matches!(&error, Error::ReadSymlinkRefused { path } if *path == link),
        "{error:?}"
    );
}

/// Every variant is nameable without a wildcard arm, so a new one does not compile unhandled.
#[test]
fn test_error_enums_are_exhaustive() {
    fn parallel(error: &Error) {
        match error {
            Error::Parse { .. }
            | Error::Io { .. }
            | Error::Decode { .. }
            | Error::Format { .. }
            | Error::EmptyDocument { .. }
            | Error::Write { .. }
            | Error::ReadSymlinkRefused { .. }
            | Error::WriteSymlinkRefused { .. }
            | Error::HardLinkRefused { .. }
            | Error::InputTooLarge { .. }
            | Error::ThreadPool { .. } => {}
            #[cfg(feature = "markdown")]
            Error::Markdown { .. } => {}
        }
    }
    fn parse(error: &ParseError) {
        match error {
            ParseError::Syntax { .. }
            | ParseError::LimitExceeded { .. }
            | ParseError::Merge { .. }
            | ParseError::SetValue { .. }
            | ParseError::Key { .. } => {}
        }
    }
    fn emit(error: &EmitError) {
        match error {
            EmitError::Format { .. }
            | EmitError::Parse { .. }
            | EmitError::ComplexFlowKey
            | EmitError::SetAsKey
            | EmitError::DepthLimitExceeded { .. }
            | EmitError::AnchorLimitExceeded { .. }
            | EmitError::TagLimitExceeded { .. }
            | EmitError::UnsupportedComment { .. } => {}
        }
    }
    parse(&fast_yaml_core::Parser::parse_str("a: [").unwrap_err());
    emit(&EmitError::SetAsKey);
    parallel(&Error::EmptyDocument {
        path: "a.yaml".into(),
    });
}

/// The batch path reports the same typed refusal.
#[test]
fn test_format_in_place_hard_link_is_a_typed_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.yaml");
    fs::write(&path, "a:    1\n").unwrap();
    fs::hard_link(&path, dir.path().join("b.yaml")).unwrap();

    let batch = FileProcessor::new().format_in_place(
        &[InPlaceTarget::new(path, HardLinkPolicy::Refuse)],
        &EmitterConfig::default(),
        CommentPolicy::default(),
    );

    assert!(
        matches!(batch.errors(), [(_, Error::HardLinkRefused { .. })]),
        "{:?}",
        batch.errors()
    );
}
