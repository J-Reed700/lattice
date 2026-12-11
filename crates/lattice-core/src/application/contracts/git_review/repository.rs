//! The repository a review opens, its refs and its commits (design §9.1).

use crate::application::ports::git_repository::{CommitSummary, RefKind, RefSummary};
use crate::domain::git_review::{HeadState, ObjectFormat};
use serde::{Deserialize, Serialize};

/// An opened repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositoryDto {
    /// The canonical worktree root.
    pub root: String,
    /// The folder's own name.
    pub name: String,
    pub head: HeadStateDto,
    /// The branch a `branch` review compares against when none is named: the
    /// repository's setting when it has one, else the detected one. Short
    /// name, as `git branch` shows it.
    pub default_branch: Option<String>,
    /// `origin/HEAD`'s target, else `main`, else `master`; `None` if none
    /// exist. Short name.
    pub detected_default_branch: Option<String>,
    pub object_format: ObjectFormatDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HeadStateDto {
    /// A branch is checked out. `name` is its short name.
    Branch {
        name: String,
        commit: String,
    },
    Detached {
        commit: String,
    },
    /// A branch with no commits yet.
    Unborn {
        name: String,
    },
}

impl From<&HeadState> for HeadStateDto {
    fn from(head: &HeadState) -> Self {
        match head {
            HeadState::Branch { name, commit } => Self::Branch {
                name: name.short().to_owned(),
                commit: commit.as_str().to_owned(),
            },
            HeadState::Detached { commit } => Self::Detached {
                commit: commit.as_str().to_owned(),
            },
            HeadState::Unborn { name } => Self::Unborn {
                name: name.short().to_owned(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ObjectFormatDto {
    Sha1,
    Sha256,
}

impl From<ObjectFormat> for ObjectFormatDto {
    fn from(format: ObjectFormat) -> Self {
        match format {
            ObjectFormat::Sha1 => Self::Sha1,
            ObjectFormat::Sha256 => Self::Sha256,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum RefKindDto {
    Local,
    Remote,
    Tag,
}

impl From<RefKind> for RefKindDto {
    fn from(kind: RefKind) -> Self {
        match kind {
            RefKind::Local => Self::Local,
            RefKind::Remote => Self::Remote,
            RefKind::Tag => Self::Tag,
        }
    }
}

/// One ref, its commit and that commit's subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RefSummaryDto {
    /// The full name, such as `refs/heads/main`.
    pub name: String,
    /// As `git branch` shows it, such as `main` or `origin/main`.
    pub short: String,
    pub kind: RefKindDto,
    pub commit: String,
    pub subject: String,
    /// Unix milliseconds.
    pub committed_at: i64,
    /// Commits on this ref and not on the default branch; `None` when there
    /// is no default branch to count against.
    pub ahead_of_default: Option<u32>,
    /// Commits on the default branch and not on this ref.
    pub behind_default: Option<u32>,
}

impl From<&RefSummary> for RefSummaryDto {
    fn from(summary: &RefSummary) -> Self {
        Self {
            name: summary.name.as_str().to_owned(),
            short: summary.name.short().to_owned(),
            kind: summary.kind.into(),
            commit: summary.commit.as_str().to_owned(),
            subject: summary.subject.clone(),
            committed_at: summary.committed_at,
            ahead_of_default: summary.ahead,
            behind_default: summary.behind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CommitSummaryDto {
    pub id: String,
    pub short_id: String,
    pub subject: String,
    /// The author's name.
    pub author: String,
    /// Unix milliseconds.
    pub authored_at: i64,
    /// First parent first.
    pub parents: Vec<String>,
}

impl From<&CommitSummary> for CommitSummaryDto {
    fn from(summary: &CommitSummary) -> Self {
        Self {
            id: summary.id.as_str().to_owned(),
            short_id: summary.id.short().to_owned(),
            subject: summary.subject.clone(),
            author: summary.author.name.clone(),
            authored_at: summary.author.at,
            parents: summary
                .parents
                .iter()
                .map(|parent| parent.as_str().to_owned())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ports::git_repository::Signature;
    use crate::domain::git_review::{CommitId, RefName};

    fn commit(seed: char) -> CommitId {
        CommitId::parse(&seed.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn head_states_name_branches_by_their_short_name() {
        let branch = HeadState::Branch {
            name: RefName::branch("feat/x").unwrap(),
            commit: commit('a'),
        };
        assert_eq!(
            HeadStateDto::from(&branch),
            HeadStateDto::Branch {
                name: "feat/x".to_owned(),
                commit: "a".repeat(40),
            }
        );
        let unborn = HeadState::Unborn {
            name: RefName::branch("main").unwrap(),
        };
        assert_eq!(
            serde_json::to_value(HeadStateDto::from(&unborn)).unwrap(),
            serde_json::json!({ "kind": "unborn", "name": "main" })
        );
        let detached = HeadState::Detached {
            commit: commit('b'),
        };
        assert_eq!(
            serde_json::to_value(HeadStateDto::from(&detached)).unwrap()["kind"],
            "detached"
        );
    }

    #[test]
    fn a_ref_keeps_its_full_name_and_shows_its_short_one() {
        let summary = RefSummary {
            name: RefName::parse("refs/remotes/origin/main").unwrap(),
            kind: RefKind::Remote,
            commit: commit('c'),
            subject: "Merge #677".to_owned(),
            committed_at: 1_700_000_000_000,
            ahead: Some(2),
            behind: None,
        };
        let dto = RefSummaryDto::from(&summary);
        assert_eq!(dto.name, "refs/remotes/origin/main");
        assert_eq!(dto.short, "origin/main");
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["kind"], "remote");
        assert_eq!(json["aheadOfDefault"], 2);
        assert!(json["behindDefault"].is_null());
        assert_eq!(json["committedAt"], 1_700_000_000_000_i64);
    }

    #[test]
    fn a_commit_lists_its_parents_first_parent_first() {
        let summary = CommitSummary {
            id: commit('d'),
            parents: vec![commit('e'), commit('f')],
            subject: "Merge".to_owned(),
            author: Signature {
                name: "Ada".to_owned(),
                email: "ada@example.com".to_owned(),
                at: 42,
            },
        };
        let dto = CommitSummaryDto::from(&summary);
        assert_eq!(dto.short_id, "ddddddd");
        assert_eq!(dto.author, "Ada");
        assert_eq!(dto.authored_at, 42);
        assert_eq!(dto.parents, vec!["e".repeat(40), "f".repeat(40)]);
    }
}
