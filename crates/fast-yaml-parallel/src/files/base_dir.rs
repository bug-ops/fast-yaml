//! Confinement of in-place formatting to one directory.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use fast_yaml_core::fs::DisplayPath;
use thiserror::Error;

use crate::atomic::SymlinkPolicy;

/// A directory that in-place targets have to stay inside.
///
/// A target is refused when it has a `..` component, lies outside the directory component by
/// component, or is reached through a symlinked directory below it, whatever its
/// [`SymlinkPolicy`] says. A followed symlink as the last component must resolve inside the
/// directory. The directory itself and its ancestors may be links.
///
/// The checks are stat-based and run before the read and before the write, so a process that
/// swaps a directory for a link between a check and the following open is not stopped.
///
/// # Examples
///
/// ```
/// use fast_yaml_parallel::BaseDir;
///
/// let dir = tempfile::tempdir()?;
/// assert!(BaseDir::new(dir.path()).is_ok());
/// assert!(BaseDir::new(dir.path().join("missing")).is_err());
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDir(Arc<Roots>);

#[derive(Debug, PartialEq, Eq)]
struct Roots {
    /// Absolute form of the path as given, which targets are compared with component-wise.
    lexical: PathBuf,
    /// Link-free form, which a followed symlink has to resolve into.
    canonical: PathBuf,
}

/// Why a path cannot serve as a [`BaseDir`].
#[derive(Debug, Error)]
pub enum BaseDirError {
    /// The path cannot be resolved, for one because it does not exist.
    #[error("base directory '{}' cannot be used: {source}", DisplayPath::new(.path))]
    Unresolved {
        /// The path as given.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: io::Error,
    },
    /// The path exists and is not a directory.
    #[error("base directory '{}' is not a directory", DisplayPath::new(.0))]
    NotADirectory(PathBuf),
}

/// The payload of the I/O error reported for a target that a [`BaseDir`] refuses.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BaseDirRefused {
    /// The path has a `..` component.
    #[error("path has a '..' component, which a base directory does not allow")]
    ParentComponent,
    /// The path does not lie inside the base directory.
    #[error("path is outside the base directory")]
    Outside,
    /// A directory below the base directory is a symlink.
    #[error("'{}' below the base directory is a symlink", DisplayPath::new(.0))]
    LinkedDirectory(PathBuf),
    /// The path is a symlink whose target lies outside the base directory.
    #[error("symlink target is outside the base directory")]
    LinkEscapes,
}

impl BaseDir {
    /// Validates `path` as the directory targets are confined to; a relative path is taken from
    /// the current directory.
    ///
    /// # Errors
    ///
    /// Returns [`BaseDirError`] when `path` does not exist, cannot be resolved or is not a
    /// directory.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, BaseDirError> {
        let path = path.as_ref();
        let unresolved = |source| BaseDirError::Unresolved {
            path: path.to_path_buf(),
            source,
        };
        let canonical = path.canonicalize().map_err(unresolved)?;
        if !canonical.is_dir() {
            return Err(BaseDirError::NotADirectory(path.to_path_buf()));
        }
        let lexical = std::path::absolute(path).map_err(unresolved)?;
        Ok(Self(Arc::new(Roots { lexical, canonical })))
    }

    /// Fails with a [`BaseDirRefused`] payload when `target` must not be touched.
    ///
    /// A component that cannot be examined passes, so the following open reports why.
    pub(crate) fn check(&self, target: &Path, symlinks: SymlinkPolicy) -> io::Result<()> {
        // Tested before `absolute`, which resolves `..` textually on Windows.
        if target.components().any(|part| part == Component::ParentDir) {
            return Err(refused(BaseDirRefused::ParentComponent));
        }
        let absolute = std::path::absolute(target)?;
        let below = absolute
            .strip_prefix(&self.0.lexical)
            .map_err(|_| refused(BaseDirRefused::Outside))?;

        let mut walked = self.0.lexical.clone();
        let mut parts = below.components().peekable();
        while let Some(part) = parts.next() {
            walked.push(part);
            if !walked
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_symlink())
            {
                continue;
            }
            if parts.peek().is_some() {
                return Err(refused(BaseDirRefused::LinkedDirectory(walked)));
            }
            if symlinks == SymlinkPolicy::Follow
                && !walked.canonicalize()?.starts_with(&self.0.canonical)
            {
                return Err(refused(BaseDirRefused::LinkEscapes));
            }
        }
        Ok(())
    }
}

fn refused(reason: BaseDirRefused) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}
