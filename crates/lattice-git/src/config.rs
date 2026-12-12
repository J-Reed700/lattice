//! The few settings of a person's git config that a review honors.
//!
//! Only these reach a result: `diff.renames=false` turns rename detection off
//! and `status.showUntrackedFiles=no` hides untracked files, as they do for
//! `git diff` and `git status`. `core.autocrlf` and `core.ignorecase` act
//! inside gix's own status walk. Every other key is ignored, so no setting can
//! change what a review shows or make it run anything.

use gix::bstr::ByteSlice;

/// The settings read from the repository's configuration, as git reads it.
pub(crate) struct Config {
    /// `status.showUntrackedFiles` is not `no`.
    pub untracked: bool,
    /// `diff.renames` is not `false`.
    pub renames: bool,
}

impl Config {
    pub(crate) fn read(handle: &gix::Repository) -> Self {
        let snapshot = handle.config_snapshot();
        let off = |key: &str| {
            snapshot.string(key).is_some_and(|value| {
                matches!(
                    value.to_str_lossy().trim().to_ascii_lowercase().as_str(),
                    "no" | "false" | "off" | "0"
                )
            })
        };
        Self {
            untracked: !off("status.showUntrackedFiles"),
            renames: !off("diff.renames"),
        }
    }
}
