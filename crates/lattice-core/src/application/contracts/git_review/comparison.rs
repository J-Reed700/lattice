//! What a review compares, on the wire (design §6.4, §9.1).

use crate::domain::git_review::{
    ChangeRequestRef, ComparisonSpec, ForgeHost, ProjectPath, RangeHead, RevSpec,
};
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};

/// The head a `range` comparison names when it means the files on disk.
const WORKTREE: &str = "worktree";

/// A comparison as the user asked it: refs and modes, not object ids.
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
        ] {
            let spec = ComparisonSpec::try_from(dto.clone()).unwrap();
            assert_eq!(ComparisonSpecDto::from(&spec), dto);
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
