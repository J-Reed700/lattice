//! Resolving a comparison against the repository as it is now (design §6.4):
//! the commits and trees its two sides are read from, and the domain's check
//! that what was asked may be compared.

use super::{tree_of, Resolved, ReviewSession};
use crate::features::git_review::errors::needs_code_host;
use lattice_core::application::ports::git_repository::TreeSource;
use lattice_core::domain::git_review::comparison::{self, ResolvedHead};
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, HeadKind, RangeHead, RefName, RevSpec,
};
use lattice_core::shared::{AppError, Result};

/// The branch a `branch` comparison names when it names no base, and what git
/// calls it (when it is a ref).
struct DefaultBase {
    spec: RevSpec,
    name: Option<RefName>,
}

/// The ref names a `branch` comparison's rules compare.
#[derive(Default)]
struct RefNames {
    default_branch: Option<RefName>,
    head_ref: Option<RefName>,
}

impl ReviewSession {
    /// The commit the default branch is at, when there is a default branch
    /// and it resolves: what refs are counted against.
    pub fn default_commit(&self, chosen: Option<&RevSpec>) -> Option<CommitId> {
        let base = self.default_base(chosen).ok()?;
        self.git().ok()?.resolve(&base.spec).ok()
    }

    /// The commit `spec` names. The repository resolves any revision. A full
    /// commit id is taken as it is when the host can be asked for it instead:
    /// there is no repository, or the repository hasn't fetched the commit.
    pub fn commit_of(&self, spec: &RevSpec) -> Result<CommitId> {
        let literal = CommitId::parse(spec.as_str());
        match self.repository.as_deref() {
            Some(git) => git.resolve(spec).or_else(|refused| {
                literal
                    .ok()
                    .filter(|_| self.remote.is_some())
                    .ok_or(refused)
            }),
            None => literal.map_err(|_| {
                AppError::InvalidInput(
                    "Without a folder on disk, a commit can only be named by its full id."
                        .to_owned(),
                )
            }),
        }
    }

    /// Resolves `asked` against the repository. `default_base` is the
    /// repository's own choice of base for a `branch` comparison; without it,
    /// the detected default branch is.
    pub fn resolve(
        &self,
        asked: &ComparisonSpec,
        default_base: Option<&RevSpec>,
    ) -> Result<Resolved> {
        asked.validate()?;
        let spec = match asked {
            ComparisonSpec::Unstaged { .. } => {
                comparison::effective(asked, self.git()?.index_is_empty()?)
            }
            other => other.clone(),
        };
        let at_head = self.git()?.head()?.commit().cloned();
        let (resolved, names) = match &spec {
            ComparisonSpec::Uncommitted { .. } => (
                Resolved::on_disk(
                    spec.includes_untracked(),
                    tree_of(at_head.as_ref()),
                    at_head.clone(),
                    None,
                    at_head,
                ),
                RefNames::default(),
            ),
            ComparisonSpec::Staged => (Resolved::staged(at_head), RefNames::default()),
            ComparisonSpec::Unstaged { .. } => (
                Resolved::on_disk(
                    spec.includes_untracked(),
                    TreeSource::Index,
                    None,
                    None,
                    at_head,
                ),
                RefNames::default(),
            ),
            ComparisonSpec::Branch { head, base } => {
                self.resolve_branch(head, base.as_ref(), default_base)?
            }
            ComparisonSpec::Commit { commit } => {
                let git = self.git()?;
                let id = git.resolve(commit)?;
                let parent = git.commit(&id)?.summary.parents.into_iter().next();
                (Resolved::committed(parent, None, id), RefNames::default())
            }
            ComparisonSpec::Range {
                base,
                head,
                three_dot,
            } => (
                self.resolve_range(base, head, *three_dot, at_head)?,
                RefNames::default(),
            ),
            ComparisonSpec::ChangeRequest(_) => return Err(needs_code_host()),
            ComparisonSpec::Document { .. }
            | ComparisonSpec::DocumentComparison { .. }
            | ComparisonSpec::FolderBaseline { .. }
            | ComparisonSpec::FolderComparison { .. } => {
                return Err(AppError::InvalidInput(
                    "This review source does not use a Git repository.".to_owned(),
                ));
            }
        };
        comparison::check_resolved(
            &spec,
            resolved.base_commit.as_ref(),
            match (resolved.head_kind, resolved.head_commit.as_ref()) {
                (HeadKind::Commit, Some(head)) => ResolvedHead::Commit(head),
                (HeadKind::Index, _) => ResolvedHead::Index,
                (HeadKind::Worktree, _) | (HeadKind::Commit, None) => ResolvedHead::Worktree,
            },
            names.default_branch.as_ref(),
            names.head_ref.as_ref(),
        )?;
        Ok(resolved)
    }

    fn resolve_branch(
        &self,
        head: &RevSpec,
        base: Option<&RevSpec>,
        default_base: Option<&RevSpec>,
    ) -> Result<(Resolved, RefNames)> {
        let head_id = self.git()?.resolve(head)?;
        // A default is needed only when no base is named: a repository with
        // no main, master or origin/HEAD can still review against `develop`.
        let (base_spec, names) = match base {
            Some(base) => (base.clone(), RefNames::default()),
            None => {
                let default = self.default_base(default_base)?;
                let names = RefNames {
                    head_ref: named_ref(head, default.name.as_ref()),
                    default_branch: default.name,
                };
                (default.spec, names)
            }
        };
        let base_id = self.git()?.resolve(&base_spec)?;
        let merge_base = self.merge_base(&base_id, &head_id, base_spec.as_str(), head.as_str())?;
        Ok((
            Resolved::committed(Some(merge_base.clone()), Some(merge_base), head_id),
            names,
        ))
    }

    fn resolve_range(
        &self,
        base: &RevSpec,
        head: &RangeHead,
        three_dot: bool,
        at_head: Option<CommitId>,
    ) -> Result<Resolved> {
        let base_id = self.git()?.resolve(base)?;
        match head {
            RangeHead::Rev(rev) => {
                let head_id = self.git()?.resolve(rev)?;
                let base_commit = if three_dot {
                    self.merge_base(&base_id, &head_id, base.as_str(), rev.as_str())?
                } else {
                    base_id
                };
                let merge_base = three_dot.then(|| base_commit.clone());
                Ok(Resolved::committed(Some(base_commit), merge_base, head_id))
            }
            RangeHead::Worktree => {
                let (base_commit, merge_base) = if three_dot {
                    let head_id = at_head.as_ref().ok_or_else(|| {
                        AppError::InvalidInput(
                            "This repository has no commits yet, so there is no history to compare from."
                                .to_owned(),
                        )
                    })?;
                    let merge_base = self.merge_base(
                        &base_id,
                        head_id,
                        base.as_str(),
                        "the checked-out commit",
                    )?;
                    (merge_base.clone(), Some(merge_base))
                } else {
                    (base_id, None)
                };
                Ok(Resolved::on_disk(
                    true,
                    TreeSource::Commit(base_commit.clone()),
                    Some(base_commit),
                    merge_base,
                    at_head,
                ))
            }
        }
    }

    /// The merge base of two commits, or a refusal that names what was asked.
    fn merge_base(
        &self,
        base: &CommitId,
        head: &CommitId,
        base_label: &str,
        head_label: &str,
    ) -> Result<CommitId> {
        self.git()?.merge_base(base, head)?.ok_or_else(|| {
            AppError::InvalidInput(format!(
                "{base_label} and {head_label} share no history, so there is no common point to compare from."
            ))
        })
    }

    /// The base a `branch` comparison uses when it names none: the
    /// repository's own choice, else the detected default branch.
    fn default_base(&self, chosen: Option<&RevSpec>) -> Result<DefaultBase> {
        if let Some(spec) = chosen {
            return Ok(DefaultBase {
                name: named_ref(spec, None),
                spec: spec.clone(),
            });
        }
        let detected = self
            .git()?
            .default_branch()?
            .ok_or_else(no_default_branch)?;
        Ok(DefaultBase {
            spec: RevSpec::parse(detected.as_str())?,
            name: Some(detected),
        })
    }

    /// The default branch as a person names it: the repository's own choice
    /// as typed, else the detected one's short name.
    pub(super) fn default_branch_label(&self, chosen: Option<&RevSpec>) -> Option<String> {
        let base = self.default_base(chosen).ok()?;
        Some(base.name.as_ref().filter(|_| chosen.is_none()).map_or_else(
            || base.spec.as_str().to_owned(),
            |name| name.short().to_owned(),
        ))
    }
}

fn no_default_branch() -> AppError {
    AppError::InvalidInput(
        "This repository has no main or master branch to compare against. Pick a base branch."
            .to_owned(),
    )
}

/// The ref a revision names, as far as its spelling says: a full ref name, the
/// short name of `known` (the default branch), or a local branch's name.
fn named_ref(spec: &RevSpec, known: Option<&RefName>) -> Option<RefName> {
    let text = spec.as_str();
    if let Some(known) = known.filter(|known| known.as_str() == text || known.short() == text) {
        return Some(known.clone());
    }
    RefName::parse(text)
        .ok()
        .or_else(|| RefName::branch(text).ok())
}
