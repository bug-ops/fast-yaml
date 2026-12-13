//! `BaseDir` confinement of in-place targets (#826).

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use fast_yaml_core::limits::MaxInputBytes;
use fast_yaml_parallel::{
    BaseDir, BaseDirError, BaseDirRefused, Error, HardLinkPolicy, InPlaceTarget, Rewrite,
    RewriteError, SymlinkPolicy,
};
use tempfile::TempDir;

struct Tree {
    root: TempDir,
}

impl Tree {
    /// `base/sub/`, `outside/victim.yaml` and `base/sub/in.yaml`.
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("base/sub")).unwrap();
        fs::create_dir(root.path().join("outside")).unwrap();
        fs::write(root.path().join("outside/victim.yaml"), "a: 1\n").unwrap();
        fs::write(root.path().join("base/sub/in.yaml"), "a: 1\n").unwrap();
        Self { root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }
}

fn rewrite(
    base: &BaseDir,
    target: PathBuf,
    symlinks: SymlinkPolicy,
) -> Result<Rewrite, RewriteError<std::convert::Infallible>> {
    InPlaceTarget::new(target, HardLinkPolicy::Refuse)
        .with_symlinks(symlinks)
        .with_base_dir(base.clone())
        .rewrite(MaxInputBytes::DEFAULT, |_| Ok(Some("a: 2\n".to_owned())))
}

fn refusal(result: Result<Rewrite, RewriteError<std::convert::Infallible>>) -> BaseDirRefused {
    let Err(RewriteError::File(Error::Io { source, .. })) = result else {
        panic!("expected a refused read, got {result:?}");
    };
    source
        .get_ref()
        .and_then(|payload| payload.downcast_ref::<BaseDirRefused>())
        .unwrap_or_else(|| panic!("not a base directory refusal: {source}"))
        .clone()
}

#[test]
fn writes_inside_a_base_reached_through_a_link() {
    let tree = Tree::new();
    symlink(tree.path("base"), tree.path("link")).unwrap();
    let base = BaseDir::new(tree.path("link")).unwrap();

    let done = rewrite(&base, tree.path("link/sub/in.yaml"), SymlinkPolicy::Refuse);
    assert_eq!(done.unwrap(), Rewrite::Written);
}

#[test]
fn refuses_escapes_without_writing() {
    let tree = Tree::new();
    symlink(tree.path("outside"), tree.path("base/dir")).unwrap();
    symlink(
        tree.path("outside/victim.yaml"),
        tree.path("base/file.yaml"),
    )
    .unwrap();
    let base = BaseDir::new(tree.path("base")).unwrap();
    let cases = [
        ("outside/victim.yaml", BaseDirRefused::Outside),
        (
            "base/sub/../../outside/victim.yaml",
            BaseDirRefused::ParentComponent,
        ),
        (
            "base/dir/victim.yaml",
            BaseDirRefused::LinkedDirectory(tree.path("base/dir")),
        ),
        ("base/file.yaml", BaseDirRefused::LinkEscapes),
    ];

    for (target, expected) in cases {
        let result = rewrite(&base, tree.path(target), SymlinkPolicy::Follow);
        assert_eq!(refusal(result), expected, "{target}");
    }
    assert_eq!(
        fs::read_to_string(tree.path("outside/victim.yaml")).unwrap(),
        "a: 1\n"
    );
}

#[test]
fn follows_a_link_that_stays_inside() {
    let tree = Tree::new();
    symlink(tree.path("base/sub/in.yaml"), tree.path("base/alias.yaml")).unwrap();
    let base = BaseDir::new(tree.path("base")).unwrap();

    let done = rewrite(&base, tree.path("base/alias.yaml"), SymlinkPolicy::Follow);
    assert_eq!(done.unwrap(), Rewrite::Written);
    assert_eq!(
        fs::read_to_string(tree.path("base/sub/in.yaml")).unwrap(),
        "a: 2\n"
    );
}

#[test]
fn rejects_a_base_that_is_not_an_existing_directory() {
    let tree = Tree::new();

    assert!(matches!(
        BaseDir::new(tree.path("missing")),
        Err(BaseDirError::Unresolved { .. })
    ));
    assert!(matches!(
        BaseDir::new(tree.path("outside/victim.yaml")),
        Err(BaseDirError::NotADirectory(_))
    ));
    assert!(BaseDir::new(Path::new("")).is_err());
}
