//! Policy of the commands that rewrite files where they are.

use fast_yaml_parallel::HardLinkPolicy;

use crate::discovery::DiscoveryOrigin;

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
