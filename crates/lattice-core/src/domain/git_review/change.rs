//! What changed: one file's change in a snapshot, and what a head is.

use super::error::{DomainResult, GitReviewError};
use super::generated::GeneratedReason;
use super::ids::{BlobId, CommitId, RefName};
use super::path::RepoPath;

/// A tree entry's mode, as git records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileMode {
    /// `100644`
    Regular,
    /// `100755`
    Executable,
    /// `120000`
    Symlink,
    /// `160000`: a submodule's commit.
    Submodule,
}

impl FileMode {
    pub const fn as_octal(self) -> &'static str {
        match self {
            Self::Regular => "100644",
            Self::Executable => "100755",
            Self::Symlink => "120000",
            Self::Submodule => "160000",
        }
    }

    pub fn parse_octal(value: &str) -> DomainResult<Self> {
        match value {
            "100644" | "100664" => Ok(Self::Regular),
            "100755" => Ok(Self::Executable),
            "120000" => Ok(Self::Symlink),
            "160000" => Ok(Self::Submodule),
            other => Err(GitReviewError::UnknownValue {
                kind: "file mode",
                value: other.to_owned(),
            }),
        }
    }
}

/// One side of a file change: the blob, its mode and its size in bytes
/// (`None` where reading it was not needed to list the change, as for a
/// submodule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobRef {
    pub id: BlobId,
    pub mode: FileMode,
    pub size: Option<u64>,
}

/// How a path changed. Similarity is a percentage, 0–100.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed { similarity: u8 },
    Copied { similarity: u8 },
    TypeChanged,
    Submodule,
}

impl ChangeStatus {
    pub const fn kind(self) -> ChangeKind {
        match self {
            Self::Added => ChangeKind::Added,
            Self::Modified => ChangeKind::Modified,
            Self::Deleted => ChangeKind::Deleted,
            Self::Renamed { .. } => ChangeKind::Renamed,
            Self::Copied { .. } => ChangeKind::Copied,
            Self::TypeChanged => ChangeKind::TypeChanged,
            Self::Submodule => ChangeKind::Submodule,
        }
    }

    pub const fn similarity(self) -> Option<u8> {
        match self {
            Self::Renamed { similarity } | Self::Copied { similarity } => Some(similarity),
            _ => None,
        }
    }

    /// Rebuilds a status from its kind and stored similarity.
    pub fn from_kind(kind: ChangeKind, similarity: Option<u8>) -> DomainResult<Self> {
        let similarity_of = |kind: &'static str| {
            similarity
                .filter(|value| *value <= 100)
                .ok_or(GitReviewError::UnknownValue {
                    kind: "similarity",
                    value: format!("{kind} without a similarity of 0–100"),
                })
        };
        Ok(match kind {
            ChangeKind::Added => Self::Added,
            ChangeKind::Modified => Self::Modified,
            ChangeKind::Deleted => Self::Deleted,
            ChangeKind::Renamed => Self::Renamed {
                similarity: similarity_of("renamed")?,
            },
            ChangeKind::Copied => Self::Copied {
                similarity: similarity_of("copied")?,
            },
            ChangeKind::TypeChanged => Self::TypeChanged,
            ChangeKind::Submodule => Self::Submodule,
        })
    }
}

/// A change's status without its payload: what filters and badges name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Submodule,
}

impl ChangeKind {
    pub const ALL: [Self; 7] = [
        Self::Added,
        Self::Modified,
        Self::Deleted,
        Self::Renamed,
        Self::Copied,
        Self::TypeChanged,
        Self::Submodule,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
            Self::Copied => "copied",
            Self::TypeChanged => "type_changed",
            Self::Submodule => "submodule",
        }
    }

    /// The badge letter (colour is never the only signal).
    pub const fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Renamed => 'R',
            Self::Copied => 'C',
            Self::TypeChanged => 'T',
            Self::Submodule => 'S',
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| GitReviewError::UnknownValue {
                kind: "change kind",
                value: value.to_owned(),
            })
    }
}

/// Added and removed line counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LineStats {
    pub added: u32,
    pub removed: u32,
}

/// One changed path in a snapshot, with what the snapshot learned about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: RepoPath,
    /// The path before a rename or copy.
    pub old_path: Option<RepoPath>,
    pub status: ChangeStatus,
    pub old: Option<BlobRef>,
    pub new: Option<BlobRef>,
    /// `None` until computed (stats are bounded in time at snapshot build).
    pub stats: Option<LineStats>,
    /// `None` until computed.
    pub whitespace_only: Option<bool>,
    pub binary: bool,
    pub generated: Option<GeneratedReason>,
    /// As the shared language table names it.
    pub language: Option<String>,
}

impl FileChange {
    /// The blob a viewed mark is compared with: the head blob, or the base
    /// blob for a deletion, which has no head.
    pub fn viewed_blob(&self) -> Option<&BlobId> {
        self.new.as_ref().or(self.old.as_ref()).map(|blob| &blob.id)
    }

    /// The path this file was renamed from. A copy has none: its source is
    /// still a file of its own, so whatever is attached to the source stays
    /// with the source rather than following to the copy.
    pub fn renamed_from(&self) -> Option<&RepoPath> {
        self.old_path
            .as_ref()
            .filter(|_| self.status.kind() == ChangeKind::Renamed)
    }

    /// The path on `side`: the old path of a rename or copy on the base side.
    pub fn path_on(&self, side: super::lines::Side) -> &RepoPath {
        match side {
            super::lines::Side::Base => self.old_path.as_ref().unwrap_or(&self.path),
            super::lines::Side::Head => &self.path,
        }
    }

    /// The blob on `side`, if that side exists.
    pub fn blob_on(&self, side: super::lines::Side) -> Option<&BlobRef> {
        match side {
            super::lines::Side::Base => self.old.as_ref(),
            super::lines::Side::Head => self.new.as_ref(),
        }
    }
}

/// What a snapshot's head side is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeadKind {
    Commit,
    /// The staged files.
    Index,
    /// The files on disk.
    Worktree,
}

impl HeadKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Index => "index",
            Self::Worktree => "worktree",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "commit" => Ok(Self::Commit),
            "index" => Ok(Self::Index),
            "worktree" => Ok(Self::Worktree),
            other => Err(GitReviewError::UnknownValue {
                kind: "head kind",
                value: other.to_owned(),
            }),
        }
    }
}

/// What `HEAD` is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadState {
    Branch {
        name: RefName,
        commit: CommitId,
    },
    Detached {
        commit: CommitId,
    },
    /// A branch with no commits yet.
    Unborn {
        name: RefName,
    },
}

impl HeadState {
    pub fn commit(&self) -> Option<&CommitId> {
        match self {
            Self::Branch { commit, .. } | Self::Detached { commit } => Some(commit),
            Self::Unborn { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: ChangeStatus, old_path: Option<&str>) -> FileChange {
        FileChange {
            path: RepoPath::parse("src/new.rs").unwrap(),
            old_path: old_path.map(|path| RepoPath::parse(path).unwrap()),
            status,
            old: None,
            new: None,
            stats: None,
            whitespace_only: None,
            binary: false,
            generated: None,
            language: None,
        }
    }

    #[test]
    fn a_rename_follows_its_old_path_and_a_copy_does_not() {
        let renamed = file(ChangeStatus::Renamed { similarity: 90 }, Some("src/old.rs"));
        let copied = file(ChangeStatus::Copied { similarity: 90 }, Some("src/old.rs"));

        assert_eq!(
            renamed.renamed_from().map(RepoPath::as_str),
            Some("src/old.rs")
        );
        assert_eq!(copied.renamed_from(), None);
        assert_eq!(file(ChangeStatus::Modified, None).renamed_from(), None);
    }
}
