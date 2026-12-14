//! What a review inspects or compares, on the wire (design §6.4, §9.1).

use super::lens::ReviewSourceKindDto;
use crate::domain::git_review::{
    ChangeRequestRef, ComparisonSpec, DocumentSource, ForgeHost, ProjectPath, RangeHead, RevSpec,
};
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};

/// The head a `range` comparison names when it means the files on disk.
const WORKTREE: &str = "worktree";

/// Where a reviewed document comes from, on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocumentSourceDto {
    File {
        path: String,
    },
    Library {
        #[serde(rename = "documentId")]
        document_id: String,
        title: String,
    },
}

impl From<DocumentSourceDto> for DocumentSource {
    fn from(dto: DocumentSourceDto) -> Self {
        match dto {
            DocumentSourceDto::File { path } => Self::File { path },
            DocumentSourceDto::Library { document_id, title } => {
                Self::Library { document_id, title }
            }
        }
    }
}

impl From<&DocumentSource> for DocumentSourceDto {
    fn from(source: &DocumentSource) -> Self {
        match source {
            DocumentSource::File { path } => Self::File { path: path.clone() },
            DocumentSource::Library { document_id, title } => Self::Library {
                document_id: document_id.clone(),
                title: title.clone(),
            },
        }
    }
}

/// A comparison as the user asked it: refs, documents, folders, or change
/// requests — not resolved object ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ComparisonSpecDto {
    /// `HEAD` against the files on disk.
    Uncommitted { untracked: bool },
    /// `HEAD` against the staged files.
    Staged,
    /// The staged files against the files on disk.
    Unstaged { untracked: bool },
    /// `head` against the merge base with `base`, or with the default branch
    /// when `base` is absent.
    Branch { head: String, base: Option<String> },
    /// One commit against its first parent.
    Commit { commit: String },
    /// `base` against `head`; `head` is a revision, or `"worktree"` for the
    /// files on disk (a branch named `worktree` is `refs/heads/worktree`).
    Range {
        base: String,
        head: String,
        #[serde(rename = "threeDot")]
        three_dot: bool,
    },
    /// A pull or merge request, by its host, project and number.
    ChangeRequest {
        host: String,
        project: String,
        number: u64,
    },
    /// Single document review/annotation with no base.
    Document { head: DocumentSourceDto },
    /// Two-document comparison / redline.
    DocumentComparison {
        base: DocumentSourceDto,
        head: DocumentSourceDto,
    },
    /// Git-less folder review: round 1 snapshots the folder, later rounds
    /// compare against the baseline.
    FolderBaseline { root: String },
    /// Git-less comparison of two folders.
    FolderComparison {
        #[serde(rename = "baseRoot")]
        base_root: String,
        #[serde(rename = "headRoot")]
        head_root: String,
    },
}

impl ComparisonSpecDto {
    /// The high-level source family this DTO targets.
    pub const fn source_kind(&self) -> ReviewSourceKindDto {
        match self {
            Self::Uncommitted { .. }
            | Self::Staged
            | Self::Unstaged { .. }
            | Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range { .. } => ReviewSourceKindDto::Git,
            Self::ChangeRequest { .. } => ReviewSourceKindDto::ChangeRequest,
            Self::Document { .. } => ReviewSourceKindDto::Document,
            Self::DocumentComparison { .. } => ReviewSourceKindDto::DocumentComparison,
            Self::FolderBaseline { .. } => ReviewSourceKindDto::FolderBaseline,
            Self::FolderComparison { .. } => ReviewSourceKindDto::FolderComparison,
        }
    }
}

impl TryFrom<ComparisonSpecDto> for ComparisonSpec {
    type Error = AppError;

    fn try_from(dto: ComparisonSpecDto) -> Result<Self, AppError> {
        Ok(match dto {
            ComparisonSpecDto::Uncommitted { untracked } => Self::Uncommitted { untracked },
            ComparisonSpecDto::Staged => Self::Staged,
            ComparisonSpecDto::Unstaged { untracked } => Self::Unstaged { untracked },
            ComparisonSpecDto::Branch { head, base } => Self::Branch {
                head: RevSpec::parse(&head)?,
                // A cleared input arrives as an empty string, not as no value.
                base: base
                    .filter(|base| !base.trim().is_empty())
                    .map(|base| RevSpec::parse(&base))
                    .transpose()?,
            },
            ComparisonSpecDto::Commit { commit } => Self::Commit {
                commit: RevSpec::parse(&commit)?,
            },
            ComparisonSpecDto::Range {
                base,
                head,
                three_dot,
            } => Self::Range {
                base: RevSpec::parse(&base)?,
                head: if head.trim() == WORKTREE {
                    RangeHead::Worktree
                } else {
                    RangeHead::Rev(RevSpec::parse(&head)?)
                },
                three_dot,
            },
            ComparisonSpecDto::ChangeRequest {
                host,
                project,
                number,
            } => Self::ChangeRequest(ChangeRequestRef::new(
                ForgeHost::parse(&host)?,
                ProjectPath::parse(&project)?,
                number,
            )?),
            ComparisonSpecDto::Document { head } => {
                let spec = Self::Document { head: head.into() };
                spec.validate()?;
                spec
            }
            ComparisonSpecDto::DocumentComparison { base, head } => {
                let spec = Self::DocumentComparison {
                    base: base.into(),
                    head: head.into(),
                };
                spec.validate()?;
                spec
            }
            ComparisonSpecDto::FolderBaseline { root } => {
                let spec = Self::FolderBaseline { root };
                spec.validate()?;
                spec
            }
            ComparisonSpecDto::FolderComparison {
                base_root,
                head_root,
            } => {
                let spec = Self::FolderComparison {
                    base_root,
                    head_root,
                };
                spec.validate()?;
                spec
            }
        })
    }
}

impl From<&ComparisonSpec> for ComparisonSpecDto {
    fn from(spec: &ComparisonSpec) -> Self {
        match spec {
            ComparisonSpec::Uncommitted { untracked } => Self::Uncommitted {
                untracked: *untracked,
            },
            ComparisonSpec::Staged => Self::Staged,
            ComparisonSpec::Unstaged { untracked } => Self::Unstaged {
                untracked: *untracked,
            },
            ComparisonSpec::Branch { head, base } => Self::Branch {
                head: head.as_str().to_owned(),
                base: base.as_ref().map(|base| base.as_str().to_owned()),
            },
            ComparisonSpec::Commit { commit } => Self::Commit {
                commit: commit.as_str().to_owned(),
            },
            ComparisonSpec::Range {
                base,
                head,
                three_dot,
            } => Self::Range {
                base: base.as_str().to_owned(),
                head: match head {
                    RangeHead::Rev(rev) => rev.as_str().to_owned(),
                    RangeHead::Worktree => WORKTREE.to_owned(),
                },
                three_dot: *three_dot,
            },
            ComparisonSpec::ChangeRequest(request) => Self::ChangeRequest {
                host: request.host.as_str().to_owned(),
                project: request.project.as_str().to_owned(),
                number: request.number,
            },
            ComparisonSpec::Document { head } => Self::Document { head: head.into() },
            ComparisonSpec::DocumentComparison { base, head } => Self::DocumentComparison {
                base: base.into(),
                head: head.into(),
            },
            ComparisonSpec::FolderBaseline { root } => Self::FolderBaseline { root: root.clone() },
            ComparisonSpec::FolderComparison {
                base_root,
                head_root,
            } => Self::FolderComparison {
                base_root: base_root.clone(),
                head_root: head_root.clone(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(value: serde_json::Value) -> ComparisonSpecDto {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn every_mode_round_trips_through_the_domain() {
        for dto in [
            ComparisonSpecDto::Uncommitted { untracked: true },
            ComparisonSpecDto::Staged,
            ComparisonSpecDto::Unstaged { untracked: false },
            ComparisonSpecDto::Branch {
                head: "feat/x".to_owned(),
                base: Some("develop".to_owned()),
            },
            ComparisonSpecDto::Branch {
                head: "feat/x".to_owned(),
                base: None,
            },
            ComparisonSpecDto::Commit {
                commit: "HEAD~2".to_owned(),
            },
            ComparisonSpecDto::Range {
                base: "v1".to_owned(),
                head: "v2".to_owned(),
                three_dot: true,
            },
            ComparisonSpecDto::Range {
                base: "main".to_owned(),
                head: "worktree".to_owned(),
                three_dot: true,
            },
            ComparisonSpecDto::ChangeRequest {
                host: "github.com".to_owned(),
                project: "owner/repo".to_owned(),
                number: 12,
            },
            ComparisonSpecDto::Document {
                head: DocumentSourceDto::File {
                    path: "/docs/Draft.docx".to_owned(),
                },
            },
            ComparisonSpecDto::DocumentComparison {
                base: DocumentSourceDto::Library {
                    document_id: "doc-1".to_owned(),
                    title: "Draft v1".to_owned(),
                },
                head: DocumentSourceDto::Library {
                    document_id: "doc-2".to_owned(),
                    title: "Draft v2".to_owned(),
                },
            },
            ComparisonSpecDto::FolderBaseline {
                root: "/docs/Manuscript".to_owned(),
            },
            ComparisonSpecDto::FolderComparison {
                base_root: "/docs/Proposal v1".to_owned(),
                head_root: "/docs/Proposal v2".to_owned(),
            },
        ] {
            let spec = ComparisonSpec::try_from(dto.clone()).unwrap();
            assert_eq!(ComparisonSpecDto::from(&spec), dto);
            assert_eq!(
                dto.source_kind(),
                ReviewSourceKindDto::from(spec.source_kind())
            );
        }
    }

    #[test]
    fn the_wire_names_follow_the_design() {
        assert_eq!(
            parsed(json!({ "mode": "range", "base": "a", "head": "b", "threeDot": false })),
            ComparisonSpecDto::Range {
                base: "a".to_owned(),
                head: "b".to_owned(),
                three_dot: false,
            }
        );
        assert_eq!(
            parsed(json!({ "mode": "staged" })),
            ComparisonSpecDto::Staged
        );
        assert_eq!(
            serde_json::to_value(ComparisonSpecDto::ChangeRequest {
                host: "gitlab.com".to_owned(),
                project: "g/p".to_owned(),
                number: 3,
            })
            .unwrap(),
            json!({ "mode": "change_request", "host": "gitlab.com", "project": "g/p", "number": 3 })
        );
        assert_eq!(
            serde_json::to_value(ComparisonSpecDto::Document {
                head: DocumentSourceDto::Library {
                    document_id: "doc-9".to_owned(),
                    title: "Paper".to_owned(),
                },
            })
            .unwrap(),
            json!({
                "mode": "document",
                "head": { "kind": "library", "documentId": "doc-9", "title": "Paper" }
            })
        );
        assert_eq!(
            serde_json::to_value(ComparisonSpecDto::DocumentComparison {
                base: DocumentSourceDto::File {
                    path: "/a/v1.md".to_owned(),
                },
                head: DocumentSourceDto::File {
                    path: "/a/v2.md".to_owned(),
                },
            })
            .unwrap(),
            json!({
                "mode": "document_comparison",
                "base": { "kind": "file", "path": "/a/v1.md" },
                "head": { "kind": "file", "path": "/a/v2.md" }
            })
        );
        assert_eq!(
            serde_json::to_value(ComparisonSpecDto::FolderBaseline {
                root: "/docs/Manuscript".to_owned(),
            })
            .unwrap(),
            json!({ "mode": "folder_baseline", "root": "/docs/Manuscript" })
        );
        assert_eq!(
            serde_json::to_value(ComparisonSpecDto::FolderComparison {
                base_root: "/docs/v1".to_owned(),
                head_root: "/docs/v2".to_owned(),
            })
            .unwrap(),
            json!({ "mode": "folder_comparison", "baseRoot": "/docs/v1", "headRoot": "/docs/v2" })
        );
    }

    #[test]
    fn a_cleared_base_means_the_default_branch() {
        let spec = ComparisonSpec::try_from(ComparisonSpecDto::Branch {
            head: "feat".to_owned(),
            base: Some("  ".to_owned()),
        })
        .unwrap();
        assert!(matches!(spec, ComparisonSpec::Branch { base: None, .. }));
    }

    #[test]
    fn values_the_domain_refuses_are_invalid_input() {
        for dto in [
            ComparisonSpecDto::Commit {
                commit: "--output=x".to_owned(),
            },
            ComparisonSpecDto::Branch {
                head: String::new(),
                base: None,
            },
            ComparisonSpecDto::ChangeRequest {
                host: "not a host".to_owned(),
                project: "o/r".to_owned(),
                number: 1,
            },
            ComparisonSpecDto::ChangeRequest {
                host: "github.com".to_owned(),
                project: "o/r".to_owned(),
                number: 0,
            },
            ComparisonSpecDto::Document {
                head: DocumentSourceDto::File {
                    path: "  ".to_owned(),
                },
            },
            ComparisonSpecDto::DocumentComparison {
                base: DocumentSourceDto::File {
                    path: "/tmp/same.md".to_owned(),
                },
                head: DocumentSourceDto::File {
                    path: "/tmp/same.md".to_owned(),
                },
            },
            ComparisonSpecDto::FolderBaseline {
                root: String::new(),
            },
            ComparisonSpecDto::FolderComparison {
                base_root: "/tmp/same/".to_owned(),
                head_root: "/tmp/same".to_owned(),
            },
        ] {
            assert!(
                matches!(
                    ComparisonSpec::try_from(dto),
                    Err(AppError::InvalidInput(_))
                ),
                "a refused value must be invalid input"
            );
        }
    }
}
