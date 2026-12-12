//! The changed files of a round, as the columns and the file rail list them
//! (design §9.1).

use crate::domain::git_review::viewed::Viewed;
use crate::domain::git_review::{BlobRef, ChangeKind, FileChange};
use serde::{Deserialize, Serialize};

/// How a path changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKindDto {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Submodule,
}

impl From<ChangeKind> for ChangeKindDto {
    fn from(kind: ChangeKind) -> Self {
        match kind {
            ChangeKind::Added => Self::Added,
            ChangeKind::Modified => Self::Modified,
            ChangeKind::Deleted => Self::Deleted,
            ChangeKind::Renamed => Self::Renamed,
            ChangeKind::Copied => Self::Copied,
            ChangeKind::TypeChanged => Self::TypeChanged,
            ChangeKind::Submodule => Self::Submodule,
        }
    }
}

impl From<ChangeKindDto> for ChangeKind {
    fn from(kind: ChangeKindDto) -> Self {
        match kind {
            ChangeKindDto::Added => Self::Added,
            ChangeKindDto::Modified => Self::Modified,
            ChangeKindDto::Deleted => Self::Deleted,
            ChangeKindDto::Renamed => Self::Renamed,
            ChangeKindDto::Copied => Self::Copied,
            ChangeKindDto::TypeChanged => Self::TypeChanged,
            ChangeKindDto::Submodule => Self::Submodule,
        }
    }
}

/// Whether the user has viewed the file's current version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ViewedDto {
    No,
    Yes,
    /// Viewed, and the file has changed since.
    ChangedSince,
}

impl From<Viewed> for ViewedDto {
    fn from(viewed: Viewed) -> Self {
        match viewed {
            Viewed::No => Self::No,
            Viewed::Yes => Self::Yes,
            Viewed::ChangedSince => Self::ChangedSince,
        }
    }
}

/// One changed path in a round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeDto {
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
    pub status: ChangeKindDto,
    /// 0–100, for a rename or copy.
    pub similarity: Option<u32>,
    pub old_blob: Option<String>,
    pub new_blob: Option<String>,
    /// Octal, as git records it (`100644`).
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    /// `None` until computed: the stats of a round are bounded in time, and a
    /// file gets them when it is first diffed.
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub binary: bool,
    /// Why the file counts as generated (`lockfile`, `minified`, …); `None`
    /// when it does not.
    pub generated: Option<String>,
    /// `None` until computed.
    pub whitespace_only: Option<bool>,
    pub language: Option<String>,
    pub viewed: ViewedDto,
    /// Discussions in the file that are still open.
    pub open_discussions: u32,
}

impl FileChangeDto {
    pub fn new(file: &FileChange, viewed: Viewed, open_discussions: u32) -> Self {
        let blob = |side: &Option<BlobRef>| side.as_ref().map(|blob| blob.id.as_str().to_owned());
        let mode =
            |side: &Option<BlobRef>| side.as_ref().map(|blob| blob.mode.as_octal().to_owned());
        Self {
            path: file.path.as_str().to_owned(),
            old_path: file.old_path.as_ref().map(|path| path.as_str().to_owned()),
            status: file.status.kind().into(),
            similarity: file.status.similarity().map(u32::from),
            old_blob: blob(&file.old),
            new_blob: blob(&file.new),
            old_mode: mode(&file.old),
            new_mode: mode(&file.new),
            added: file.stats.map(|stats| stats.added),
            removed: file.stats.map(|stats| stats.removed),
            binary: file.binary,
            generated: file.generated.map(|reason| reason.as_str().to_owned()),
            whitespace_only: file.whitespace_only,
            language: file.language.clone(),
            viewed: viewed.into(),
            open_discussions,
        }
    }
}

/// How many files a filter hid for one reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HiddenCountDto {
    /// `status`, `path`, `pathText`, `language`, `generated`,
    /// `whitespaceOnly`, `viewed`, `noDiscussions` or `noUnresolved`.
    pub reason: String,
    pub count: u32,
}

/// The files a filter shows, and what it hid, so the filter never hides a
/// file without saying so: `files.len()` plus the counts in `hidden_by` is
/// `total`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeListDto {
    pub snapshot_id: String,
    /// The files shown, in tree order.
    pub files: Vec<FileChangeDto>,
    /// Every file of the round, shown or not.
    pub total: u32,
    /// In the order the rules are tried in.
    pub hidden_by: Vec<HiddenCountDto>,
    /// The round's change set hit a bound, so it is not all of the changes.
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::git_review::{
        BlobId, BlobRef, ChangeStatus, FileMode, GeneratedReason, LineStats, RepoPath,
    };

    fn blob(seed: char, mode: FileMode) -> Option<BlobRef> {
        Some(BlobRef {
            id: BlobId::parse(&seed.to_string().repeat(40)).unwrap(),
            mode,
            size: Some(10),
        })
    }

    #[test]
    fn a_renamed_file_names_both_paths_and_both_versions() {
        let file = FileChange {
            path: RepoPath::parse("src/new.rs").unwrap(),
            old_path: Some(RepoPath::parse("src/old.rs").unwrap()),
            status: ChangeStatus::Renamed { similarity: 87 },
            old: blob('a', FileMode::Regular),
            new: blob('b', FileMode::Executable),
            stats: Some(LineStats {
                added: 3,
                removed: 1,
            }),
            whitespace_only: Some(false),
            binary: false,
            generated: Some(GeneratedReason::Lockfile),
            language: Some("rust".to_owned()),
        };
        let dto = FileChangeDto::new(&file, Viewed::ChangedSince, 2);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["path"], "src/new.rs");
        assert_eq!(json["oldPath"], "src/old.rs");
        assert_eq!(json["status"], "renamed");
        assert_eq!(json["similarity"], 87);
        assert_eq!(json["oldMode"], "100644");
        assert_eq!(json["newMode"], "100755");
        assert_eq!(json["oldBlob"], "a".repeat(40));
        assert_eq!(json["added"], 3);
        assert_eq!(json["removed"], 1);
        assert_eq!(json["generated"], "lockfile");
        assert_eq!(json["whitespaceOnly"], false);
        assert_eq!(json["viewed"], "changedSince");
        assert_eq!(json["openDiscussions"], 2);
    }

    #[test]
    fn what_is_not_known_yet_is_null_rather_than_zero() {
        let file = FileChange {
            path: RepoPath::parse("a.rs").unwrap(),
            old_path: None,
            status: ChangeStatus::Added,
            old: None,
            new: blob('c', FileMode::Regular),
            stats: None,
            whitespace_only: None,
            binary: false,
            generated: None,
            language: None,
        };
        let json = serde_json::to_value(FileChangeDto::new(&file, Viewed::No, 0)).unwrap();
        for key in [
            "added",
            "removed",
            "whitespaceOnly",
            "oldBlob",
            "similarity",
        ] {
            assert!(json[key].is_null(), "{key} stays null");
        }
        assert_eq!(json["status"], "added");
        assert_eq!(json["viewed"], "no");
    }

    #[test]
    fn change_kinds_convert_both_ways() {
        for kind in ChangeKind::ALL {
            assert_eq!(ChangeKind::from(ChangeKindDto::from(kind)), kind);
        }
        assert_eq!(
            serde_json::to_value(ChangeKindDto::TypeChanged).unwrap(),
            "type_changed"
        );
    }
}
