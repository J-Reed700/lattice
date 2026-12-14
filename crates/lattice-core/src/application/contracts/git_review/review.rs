//! A review, its latest round and whether the repository has moved on from
//! it (design §4.3, §9.1).

use super::comparison::ComparisonSpecDto;
use super::forge::{ChangeRequestSummaryDto, ReviewSourceDto};
use super::lens::{ReviewLensDto, ReviewSourceKindDto};
use crate::domain::git_review::HeadKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ReviewStateDto {
    Open,
    Done,
}

/// What a snapshot's head side is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum HeadKindDto {
    /// A commit.
    Commit,
    /// The staged files.
    Index,
    /// The files on disk.
    Worktree,
}

impl From<HeadKind> for HeadKindDto {
    fn from(kind: HeadKind) -> Self {
        match kind {
            HeadKind::Commit => Self::Commit,
            HeadKind::Index => Self::Index,
            HeadKind::Worktree => Self::Worktree,
        }
    }
}

/// A review in a list: what it compares and where it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitReviewSummaryDto {
    pub id: String,
    /// The repository's canonical root; `None` for a change request reviewed
    /// without a clone.
    pub root: Option<String>,
    pub title: String,
    pub comparison: ComparisonSpecDto,
    /// Review lens framing AI passes and checklists for this review.
    #[serde(default)]
    pub lens: ReviewLensDto,
    /// The high-level source family this review reads from.
    #[serde(default)]
    pub source_kind: ReviewSourceKindDto,
    pub state: ReviewStateDto,
    /// The latest round's number; rounds count from 1.
    pub latest_sequence: u32,
    /// Files in the latest round.
    pub files_changed: u32,
    /// Added lines over the files whose stats are known, generated files
    /// left out: a lockfile's thousands of lines are not what is being sized
    /// up, and the total must not jump when one is opened.
    pub added: u32,
    /// Removed lines, over the same files.
    pub removed: u32,
    /// Every file's stats, generated files aside, are in `added` and
    /// `removed`. False while some are still to be computed (they are when a
    /// file is first diffed), so the totals are a lower bound.
    pub stats_complete: bool,
    pub open_discussions: u32,
    pub draft_comments: u32,
    /// Posted comments no handoff has carried to a chat yet.
    pub unsent_comments: u32,
    /// Unix milliseconds.
    pub updated_at: i64,
}

/// One round: the comparison resolved to object ids at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDto {
    pub id: String,
    /// The round's number, from 1.
    pub sequence: u32,
    /// `None` for the empty tree.
    pub base_commit: Option<String>,
    /// When the comparison used one.
    pub merge_base: Option<String>,
    pub head_kind: HeadKindDto,
    /// The commit named, for a `commit` head; `HEAD` at the time otherwise
    /// (`None` when unborn).
    pub head_commit: Option<String>,
    /// Unix milliseconds.
    pub created_at: i64,
    /// The change set hit a bound (files, or untracked files), so the list is
    /// not all of it.
    pub truncated: bool,
}

/// Whether the repository has moved on from the latest round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StalenessDto {
    /// A refresh would show something other than this round.
    pub stale: bool,
    /// The head commit is another one: a new commit, a rebase, a checkout.
    pub head_moved: bool,
    /// The base, the staged files or the files on disk differ.
    pub files_changed: bool,
    /// Commits reachable from the new head and not from the round's head,
    /// when the head moved and both are commits (at most 1,000 are counted).
    pub new_commits: Option<u32>,
}

impl StalenessDto {
    /// A round just made: nothing has moved.
    pub const FRESH: Self = Self {
        stale: false,
        head_moved: false,
        files_changed: false,
        new_commits: None,
    };
}

/// A review with its latest round and its staleness: the summary's fields,
/// spelled out rather than flattened so the generated TypeScript stays one
/// plain object type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitReviewDto {
    pub id: String,
    pub root: Option<String>,
    pub title: String,
    pub comparison: ComparisonSpecDto,
    /// Review lens framing AI passes and checklists for this review.
    #[serde(default)]
    pub lens: ReviewLensDto,
    /// The high-level source family this review reads from.
    #[serde(default)]
    pub source_kind: ReviewSourceKindDto,
    pub state: ReviewStateDto,
    pub latest_sequence: u32,
    pub files_changed: u32,
    pub added: u32,
    pub removed: u32,
    pub stats_complete: bool,
    pub open_discussions: u32,
    pub draft_comments: u32,
    pub unsent_comments: u32,
    pub updated_at: i64,
    pub snapshot: SnapshotDto,
    pub staleness: StalenessDto,
    /// The pull or merge request the review is linked to, as it was last
    /// read from its host.
    pub change_request: Option<ChangeRequestSummaryDto>,
    /// Where the latest round was read from: the repository on disk, or the
    /// host's API (the toolbar then says "Reading from GitHub").
    pub source: ReviewSourceDto,
}

impl GitReviewDto {
    pub fn new(
        summary: GitReviewSummaryDto,
        snapshot: SnapshotDto,
        staleness: StalenessDto,
    ) -> Self {
        let GitReviewSummaryDto {
            id,
            root,
            title,
            comparison,
            lens,
            source_kind,
            state,
            latest_sequence,
            files_changed,
            added,
            removed,
            stats_complete,
            open_discussions,
            draft_comments,
            unsent_comments,
            updated_at,
        } = summary;
        Self {
            id,
            root,
            title,
            comparison,
            lens,
            source_kind,
            state,
            latest_sequence,
            files_changed,
            added,
            removed,
            stats_complete,
            open_discussions,
            draft_comments,
            unsent_comments,
            updated_at,
            snapshot,
            staleness,
            change_request: None,
            source: ReviewSourceDto::Local,
        }
    }

    /// The review of a change request: which one, and where its latest round
    /// was read from.
    pub fn linked(self, change_request: ChangeRequestSummaryDto, source: ReviewSourceDto) -> Self {
        Self {
            change_request: Some(change_request),
            source,
            ..self
        }
    }
}

/// What a refresh (or a new comparison) did to the review's discussions, with
/// the review as it now stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RefreshOutcomeDto {
    pub review: GitReviewDto,
    /// Discussions whose lines survived at new line numbers.
    pub moved: u32,
    /// Discussions whose lines changed this round; each stays as a quote. One
    /// that was already outdated is not counted again.
    pub outdated: u32,
    /// Discussions whose file left the change set this round.
    pub file_gone: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> GitReviewSummaryDto {
        GitReviewSummaryDto {
            id: "r1".to_owned(),
            root: Some("/work/lattice".to_owned()),
            title: "Uncommitted changes".to_owned(),
            comparison: ComparisonSpecDto::Uncommitted { untracked: true },
            lens: ReviewLensDto::default(),
            source_kind: ReviewSourceKindDto::Git,
            state: ReviewStateDto::Open,
            latest_sequence: 2,
            files_changed: 14,
            added: 412,
            removed: 97,
            stats_complete: false,
            open_discussions: 1,
            draft_comments: 2,
            unsent_comments: 3,
            updated_at: 1_700_000_000_000,
        }
    }

    fn snapshot() -> SnapshotDto {
        SnapshotDto {
            id: "s2".to_owned(),
            sequence: 2,
            base_commit: Some("a".repeat(40)),
            merge_base: None,
            head_kind: HeadKindDto::Worktree,
            head_commit: Some("b".repeat(40)),
            created_at: 1_700_000_000_001,
            truncated: false,
        }
    }

    #[test]
    fn a_review_carries_its_summary_beside_its_round_and_staleness() {
        let review = GitReviewDto::new(summary(), snapshot(), StalenessDto::FRESH);
        let json = serde_json::to_value(&review).unwrap();
        let expected = serde_json::to_value(summary()).unwrap();
        for (key, value) in expected.as_object().unwrap() {
            assert_eq!(&json[key], value, "{key} must match the summary's");
        }
        assert_eq!(json["snapshot"]["headKind"], "worktree");
        assert_eq!(json["snapshot"]["sequence"], 2);
        assert_eq!(json["staleness"]["stale"], false);
        assert!(json["staleness"]["newCommits"].is_null());
        assert!(json["changeRequest"].is_null());
        assert_eq!(json["source"], "local");
    }

    #[test]
    fn the_wire_names_follow_the_design() {
        let json = serde_json::to_value(summary()).unwrap();
        for key in [
            "lens",
            "sourceKind",
            "latestSequence",
            "filesChanged",
            "statsComplete",
            "openDiscussions",
            "draftComments",
            "unsentComments",
            "updatedAt",
        ] {
            assert!(json.get(key).is_some(), "{key} is on the wire");
        }
        assert_eq!(json["lens"]["kind"], "auto");
        assert_eq!(json["sourceKind"], "git");
        assert_eq!(json["state"], "open");
        assert_eq!(json["comparison"]["mode"], "uncommitted");
    }

    #[test]
    fn legacy_summary_json_without_lens_or_source_kind_uses_defaults() {
        let mut value = serde_json::to_value(summary()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("lens");
        object.remove("sourceKind");

        let decoded: GitReviewSummaryDto = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.lens, ReviewLensDto::default());
        assert_eq!(decoded.source_kind, ReviewSourceKindDto::Git);
    }
}
