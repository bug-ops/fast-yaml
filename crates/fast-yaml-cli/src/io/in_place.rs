//! Policy of the commands that rewrite files where they are.

use fast_yaml_parallel::{Error as ParallelError, HardLinkPolicy};

use crate::discovery::DiscoveryOrigin;

/// Which write the library refused by policy, so that a command can say what to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteAdvice {
    /// The file has several hard links.
    HardLink,
    /// The path is a symbolic link.
    Symlink,
}

/// The advice for a failed file, `None` when the failure is no refusal.
pub const fn write_advice(error: &ParallelError) -> Option<WriteAdvice> {
    match error {
        ParallelError::HardLinkRefused { .. } => Some(WriteAdvice::HardLink),
        ParallelError::ReadSymlinkRefused { .. } | ParallelError::WriteSymlinkRefused { .. } => {
            Some(WriteAdvice::Symlink)
        }
        ParallelError::Parse { .. }
        | ParallelError::Io { .. }
        | ParallelError::Decode { .. }
        | ParallelError::Format { .. }
        | ParallelError::Markdown { .. }
        | ParallelError::EmptyDocument { .. }
        | ParallelError::Write { .. }
        | ParallelError::InputTooLarge(_)
        | ParallelError::ThreadPool(_) => None,
    }
}

/// Appended to a hard-link refusal to say how to write the file anyway.
pub const HARD_LINK_HINT: &str = "found by a directory walk or glob; name the file as a path argument to write through its links";

/// Files named by the user are written through their hard links; files found by a walk or glob
/// are refused so that an unrelated name for the same inode is never rewritten silently.
pub const fn hard_link_policy(origin: DiscoveryOrigin) -> HardLinkPolicy {
    match origin {
        DiscoveryOrigin::DirectPath | DiscoveryOrigin::StdinList => HardLinkPolicy::WriteInPlace,
        DiscoveryOrigin::DirectoryWalk | DiscoveryOrigin::GlobExpansion => HardLinkPolicy::Refuse,
    }
}
