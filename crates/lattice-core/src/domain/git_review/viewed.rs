//! What "viewed" means for a file (design §4.4, §7.2).
//!
//! Marking a file viewed records the blob that was shown. The mark is about
//! that version: when the file changes in a later snapshot the blobs differ,
//! and the file reads as changed since it was viewed, as it does on GitHub.

use super::change::FileChange;
use super::ids::BlobId;
use super::path::RepoPath;

/// A user's "viewed" mark on one file of a review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub path: RepoPath,
    /// The file's head blob when it was marked (its base blob for a
    /// deletion, which has no head).
    pub blob: BlobId,
    /// Unix milliseconds.
    pub viewed_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Viewed {
    #[default]
    No,
    Yes,
    /// Marked viewed, and the file has changed since.
    ChangedSince,
}

impl Viewed {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::No => "no",
            Self::Yes => "yes",
            Self::ChangedSince => "changedSince",
        }
    }
}

/// Whether `file` counts as viewed given the `mark` stored for its path.
///
/// `No` without a mark, and for a mark of another path (identical content
/// elsewhere says nothing about this file). `Yes` when the mark's blob is the
/// file's current one: its head blob, or for a deletion its base blob, which
/// is what [`FileChange::viewed_blob`] gives. `ChangedSince` otherwise.
pub fn is_viewed(mark: Option<&Mark>, file: &FileChange) -> Viewed {
    match mark {
        Some(mark) if mark.path == file.path => {
            if file.viewed_blob() == Some(&mark.blob) {
                Viewed::Yes
            } else {
                Viewed::ChangedSince
            }
        }
        _ => Viewed::No,
    }
}

#[cfg(test)]
mod tests {
    use super::super::change::{BlobRef, ChangeStatus, FileMode};
    use super::*;

    fn blob(n: u8) -> BlobId {
        BlobId::parse(&format!("{n:02x}").repeat(20)).unwrap()
    }

    fn side(n: u8) -> Option<BlobRef> {
        Some(BlobRef {
            id: blob(n),
            mode: FileMode::Regular,
            size: None,
        })
    }

    fn change(path: &str, status: ChangeStatus, old: Option<u8>, new: Option<u8>) -> FileChange {
        FileChange {
            path: RepoPath::parse(path).unwrap(),
            old_path: None,
            status,
            old: old.and_then(side),
            new: new.and_then(side),
            stats: None,
            whitespace_only: None,
            binary: false,
            generated: None,
            language: None,
        }
    }

    fn mark(path: &str, n: u8) -> Mark {
        Mark {
            path: RepoPath::parse(path).unwrap(),
            blob: blob(n),
            viewed_at: 1_000,
        }
    }

    #[test]
    fn a_file_without_a_mark_is_not_viewed() {
        let file = change("a.rs", ChangeStatus::Modified, Some(1), Some(2));
        assert_eq!(is_viewed(None, &file), Viewed::No);
    }

    #[test]
    fn a_mark_of_the_current_head_blob_is_viewed() {
        let file = change("a.rs", ChangeStatus::Modified, Some(1), Some(2));
        assert_eq!(is_viewed(Some(&mark("a.rs", 2)), &file), Viewed::Yes);
    }

    #[test]
    fn a_mark_of_an_older_blob_is_changed_since() {
        let file = change("a.rs", ChangeStatus::Modified, Some(1), Some(3));
        assert_eq!(
            is_viewed(Some(&mark("a.rs", 2)), &file),
            Viewed::ChangedSince
        );
        // Marking the base blob is not viewing the head.
        assert_eq!(
            is_viewed(Some(&mark("a.rs", 1)), &file),
            Viewed::ChangedSince
        );
    }

    #[test]
    fn a_deletion_is_compared_by_its_base_blob() {
        let deleted = change("gone.rs", ChangeStatus::Deleted, Some(7), None);
        assert_eq!(is_viewed(Some(&mark("gone.rs", 7)), &deleted), Viewed::Yes);
        assert_eq!(
            is_viewed(Some(&mark("gone.rs", 8)), &deleted),
            Viewed::ChangedSince
        );
    }

    #[test]
    fn a_file_with_no_blob_at_all_cannot_match_a_mark() {
        let nothing = change("odd.rs", ChangeStatus::Modified, None, None);
        assert_eq!(
            is_viewed(Some(&mark("odd.rs", 1)), &nothing),
            Viewed::ChangedSince
        );
    }

    #[test]
    fn a_mark_of_another_path_says_nothing_about_this_file() {
        let file = change("b.rs", ChangeStatus::Added, None, Some(2));
        assert_eq!(is_viewed(Some(&mark("a.rs", 2)), &file), Viewed::No);
    }

    #[test]
    fn viewed_spells_as_the_wire_does() {
        assert_eq!(Viewed::No.as_str(), "no");
        assert_eq!(Viewed::Yes.as_str(), "yes");
        assert_eq!(Viewed::ChangedSince.as_str(), "changedSince");
        assert_eq!(Viewed::default(), Viewed::No);
    }
}
