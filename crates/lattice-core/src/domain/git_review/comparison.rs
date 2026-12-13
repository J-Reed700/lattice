//! What a review inspects or compares, as the user asked it (design §6.4).
//! Stored as asked and resolved again on every refresh.

use super::change::HeadKind;
use super::error::{DomainResult, GitReviewError};
use super::forge::ChangeRequestRef;
use super::ids::{CommitId, RefName, RevSpec};
use std::fmt;

/// Where a reviewed document comes from: a file on disk or an indexed
/// Library document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DocumentSource {
    File { path: String },
    Library { document_id: String, title: String },
}

impl DocumentSource {
    /// Human-readable display name: the file basename for disk files, or the
    /// document's title (falling back to its id) for Library documents.
    pub fn display_name(&self) -> &str {
        match self {
            Self::File { path } => path_basename(path),
            Self::Library { document_id, title } => {
                let trimmed = title.trim();
                if trimmed.is_empty() {
                    document_id.trim()
                } else {
                    trimmed
                }
            }
        }
    }

    /// Reject empty paths/ids and NUL characters before any I/O is attempted.
    pub fn validate(&self, role: &str) -> DomainResult<()> {
        match self {
            Self::File { path } => validate_disk_path(path, role),
            Self::Library { document_id, title } => {
                if document_id.trim().is_empty() {
                    return Err(GitReviewError::InvalidComparison(format!(
                        "The {role} needs a Library document id."
                    )));
                }
                if document_id.contains('\0') || title.contains('\0') {
                    return Err(GitReviewError::InvalidComparison(format!(
                        "The {role} cannot contain a NUL character."
                    )));
                }
                Ok(())
            }
        }
    }

    /// Whether two sources refer to the same underlying document.
    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File { path: a }, Self::File { path: b }) => {
                normalize_path_for_eq(a) == normalize_path_for_eq(b)
            }
            (
                Self::Library {
                    document_id: a, ..
                },
                Self::Library {
                    document_id: b, ..
                },
            ) => a.trim() == b.trim(),
            _ => false,
        }
    }
}

/// The high-level source family a review reads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewSourceKind {
    Git,
    ChangeRequest,
    Document,
    DocumentComparison,
    FolderBaseline,
    FolderComparison,
}

impl ReviewSourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::ChangeRequest => "change_request",
            Self::Document => "document",
            Self::DocumentComparison => "document_comparison",
            Self::FolderBaseline => "folder_baseline",
            Self::FolderComparison => "folder_comparison",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "git" => Ok(Self::Git),
            "change_request" => Ok(Self::ChangeRequest),
            "document" => Ok(Self::Document),
            "document_comparison" => Ok(Self::DocumentComparison),
            "folder_baseline" => Ok(Self::FolderBaseline),
            "folder_comparison" => Ok(Self::FolderComparison),
            other => Err(GitReviewError::UnknownValue {
                kind: "review source kind",
                value: other.to_owned(),
            }),
        }
    }
}

impl fmt::Display for ReviewSourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The head of a `range` comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangeHead {
    Rev(RevSpec),
    /// The files on disk, for "+ uncommitted" on top of a branch.
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComparisonSpec {
    /// `HEAD` (the empty tree if unborn) against the files on disk.
    Uncommitted { untracked: bool },
    /// `HEAD` against the index.
    Staged,
    /// The index against the files on disk.
    Unstaged { untracked: bool },
    /// `merge-base(base ?? default branch, head)` against `head`.
    Branch {
        head: RevSpec,
        base: Option<RevSpec>,
    },
    /// The commit's first parent (the empty tree for a root commit) against
    /// the commit.
    Commit { commit: RevSpec },
    /// `base` (or `merge-base(base, head)` when `three_dot`) against `head`.
    Range {
        base: RevSpec,
        head: RangeHead,
        three_dot: bool,
    },
    /// A pull or merge request: its merge base against its head.
    ChangeRequest(ChangeRequestRef),
    /// Single document review/annotation with no base.
    Document { head: DocumentSource },
    /// Two-document comparison / redline.
    DocumentComparison {
        base: DocumentSource,
        head: DocumentSource,
    },
    /// Git-less folder review: round 1 snapshots the folder, later rounds
    /// compare against the baseline.
    FolderBaseline { root: String },
    /// Git-less comparison of two folders.
    FolderComparison {
        base_root: String,
        head_root: String,
    },
}

impl ComparisonSpec {
    /// The mode's name, as stored and sent.
    pub const fn mode(&self) -> &'static str {
        match self {
            Self::Uncommitted { .. } => "uncommitted",
            Self::Staged => "staged",
            Self::Unstaged { .. } => "unstaged",
            Self::Branch { .. } => "branch",
            Self::Commit { .. } => "commit",
            Self::Range { .. } => "range",
            Self::ChangeRequest(_) => "change_request",
            Self::Document { .. } => "document",
            Self::DocumentComparison { .. } => "document_comparison",
            Self::FolderBaseline { .. } => "folder_baseline",
            Self::FolderComparison { .. } => "folder_comparison",
        }
    }

    /// What the head side of every snapshot of this comparison is.
    pub const fn head_kind(&self) -> HeadKind {
        match self {
            Self::Uncommitted { .. }
            | Self::Unstaged { .. }
            | Self::Document { .. }
            | Self::DocumentComparison { .. }
            | Self::FolderBaseline { .. }
            | Self::FolderComparison { .. } => HeadKind::Worktree,
            Self::Range {
                head: RangeHead::Worktree,
                ..
            } => HeadKind::Worktree,
            Self::Staged => HeadKind::Index,
            Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range {
                head: RangeHead::Rev(_),
                ..
            }
            | Self::ChangeRequest(_) => HeadKind::Commit,
        }
    }

    /// Whether untracked files count as changes (only git worktree heads have
    /// them).
    pub const fn includes_untracked(&self) -> bool {
        match self {
            Self::Uncommitted { untracked } | Self::Unstaged { untracked } => *untracked,
            Self::Range {
                head: RangeHead::Worktree,
                ..
            } => true,
            Self::Staged
            | Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range {
                head: RangeHead::Rev(_),
                ..
            }
            | Self::ChangeRequest(_)
            | Self::Document { .. }
            | Self::DocumentComparison { .. }
            | Self::FolderBaseline { .. }
            | Self::FolderComparison { .. } => false,
        }
    }

    /// Whether this comparison reads from a Git repository or code forge.
    pub const fn is_git(&self) -> bool {
        match self {
            Self::Uncommitted { .. }
            | Self::Staged
            | Self::Unstaged { .. }
            | Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range { .. }
            | Self::ChangeRequest(_) => true,
            Self::Document { .. }
            | Self::DocumentComparison { .. }
            | Self::FolderBaseline { .. }
            | Self::FolderComparison { .. } => false,
        }
    }

    /// Whether this review inspects a single document without a base.
    pub const fn is_single_document(&self) -> bool {
        matches!(self, Self::Document { .. })
    }

    /// The broad source family this comparison belongs to.
    pub const fn source_kind(&self) -> ReviewSourceKind {
        match self {
            Self::Uncommitted { .. }
            | Self::Staged
            | Self::Unstaged { .. }
            | Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range { .. } => ReviewSourceKind::Git,
            Self::ChangeRequest(_) => ReviewSourceKind::ChangeRequest,
            Self::Document { .. } => ReviewSourceKind::Document,
            Self::DocumentComparison { .. } => ReviewSourceKind::DocumentComparison,
            Self::FolderBaseline { .. } => ReviewSourceKind::FolderBaseline,
            Self::FolderComparison { .. } => ReviewSourceKind::FolderComparison,
        }
    }
}

impl ComparisonSpec {
    /// Whether a review made with this comparison may be pointed at another.
    ///
    /// A change request's review compares that request, and its rounds,
    /// threads and verdicts belong to the request on the code host, so another
    /// comparison would leave it neither one thing nor the other. When the
    /// caller also knows the replacement spec, prefer
    /// [`Self::check_replaceable_with`] so Git and non-Git reviews cannot cross
    /// source families.
    pub fn check_replaceable(&self) -> DomainResult<()> {
        match self {
            Self::ChangeRequest(_) => Err(GitReviewError::Refused(
                "A review of a pull or merge request compares that request. To compare something else, start a new review."
                    .to_owned(),
            )),
            Self::Uncommitted { .. }
            | Self::Staged
            | Self::Unstaged { .. }
            | Self::Branch { .. }
            | Self::Commit { .. }
            | Self::Range { .. }
            | Self::Document { .. }
            | Self::DocumentComparison { .. }
            | Self::FolderBaseline { .. }
            | Self::FolderComparison { .. } => Ok(()),
        }
    }

    /// Whether a review with `self` may be switched to `next`.
    ///
    /// Enforces [`Self::check_replaceable`], forbids switching into a change
    /// request, and forbids crossing between Git comparisons and non-Git
    /// document/folder reviews.
    pub fn check_replaceable_with(&self, next: &Self) -> DomainResult<()> {
        self.check_replaceable()?;
        if matches!(next, Self::ChangeRequest(_)) {
            return Err(GitReviewError::Refused(
                "A review cannot be switched into a pull or merge request. Open the change request as a new review."
                    .to_owned(),
            ));
        }
        if self.is_git() && !next.is_git() {
            return Err(GitReviewError::Refused(
                "A Git repository review cannot be switched to a document or folder source. Start a new review instead."
                    .to_owned(),
            ));
        }
        if !self.is_git() && next.is_git() {
            return Err(GitReviewError::Refused(
                "A document or folder review cannot be switched to a Git comparison. Start a new review instead."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// What can be refused before anything is resolved: two sides spelled the
    /// same, empty paths or document ids, and a change request with no number.
    /// Whether git sides resolve to different commits is [`check_resolved`]'s
    /// to say.
    pub fn validate(&self) -> DomainResult<()> {
        match self {
            Self::Uncommitted { .. } | Self::Staged | Self::Unstaged { .. } => Ok(()),
            Self::Branch {
                head,
                base: Some(base),
            } if base == head => Err(same_sides("revision")),
            Self::Branch { .. } | Self::Commit { .. } => Ok(()),
            Self::Range {
                base,
                head: RangeHead::Rev(head),
                ..
            } if base == head => Err(same_sides("revision")),
            Self::Range { .. } => Ok(()),
            Self::ChangeRequest(request) if request.number == 0 => {
                Err(GitReviewError::InvalidComparison(
                    "A change request's number starts at 1.".to_owned(),
                ))
            }
            Self::ChangeRequest(_) => Ok(()),
            Self::Document { head } => head.validate("document"),
            Self::DocumentComparison { base, head } => {
                base.validate("base document")?;
                head.validate("head document")?;
                if base.same_target(head) {
                    return Err(same_sides("document"));
                }
                Ok(())
            }
            Self::FolderBaseline { root } => validate_disk_path(root, "folder"),
            Self::FolderComparison {
                base_root,
                head_root,
            } => {
                validate_disk_path(base_root, "base folder")?;
                validate_disk_path(head_root, "head folder")?;
                if normalize_path_for_eq(base_root) == normalize_path_for_eq(head_root) {
                    return Err(same_sides("folder"));
                }
                Ok(())
            }
        }
    }
}

/// The head side of a comparison once a repository has resolved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedHead<'a> {
    Commit(&'a CommitId),
    Index,
    Worktree,
}

impl ResolvedHead<'_> {
    pub const fn kind(&self) -> HeadKind {
        match self {
            Self::Commit(_) => HeadKind::Commit,
            Self::Index => HeadKind::Index,
            Self::Worktree => HeadKind::Worktree,
        }
    }
}

/// The rules for a comparison once it is resolved (design §6.4).
///
/// The head must be the kind the comparison asks for. When both sides are
/// commits they must differ: "nothing to compare" is refused, not shown as an
/// empty review. A `branch` comparison with no base of its own compares
/// against the default branch, so reviewing the default branch that way
/// compares it with itself; that case is refused with a message that says
/// what to pick instead. `head_ref` is the ref the head revision named, if it
/// named one, and `default_branch` the repository's default; a local branch
/// and its remote counterpart count as the same branch.
pub fn check_resolved(
    spec: &ComparisonSpec,
    base: Option<&CommitId>,
    head: ResolvedHead<'_>,
    default_branch: Option<&RefName>,
    head_ref: Option<&RefName>,
) -> DomainResult<()> {
    if head.kind() != spec.head_kind() {
        return Err(GitReviewError::InvalidComparison(format!(
            "This {} comparison can't end at {}.",
            spec.mode().replace('_', " "),
            match head.kind() {
                HeadKind::Commit => "a commit",
                HeadKind::Index => "the staged files",
                HeadKind::Worktree => "the files on disk",
            }
        )));
    }
    let (Some(base), ResolvedHead::Commit(head)) = (base, head) else {
        return Ok(());
    };
    if base != head {
        return Ok(());
    }
    // The same commit on both sides. Say why when it is the default branch.
    let default_itself = match (spec, default_branch, head_ref) {
        (ComparisonSpec::Branch { base: None, .. }, Some(default), Some(head_ref)) => {
            branch_name(default).filter(|name| Some(*name) == branch_name(head_ref))
        }
        _ => None,
    };
    Err(match default_itself {
        Some(name) => GitReviewError::InvalidComparison(format!("Pick a branch other than {name}")),
        None => same_sides("commit"),
    })
}

/// What a comparison really is for this repository: `unstaged` against an
/// index with no entries has nothing to be unstaged from, so it is
/// `uncommitted`, with the same choice about untracked files.
pub fn effective(spec: &ComparisonSpec, index_is_empty: bool) -> ComparisonSpec {
    match spec {
        ComparisonSpec::Unstaged { untracked } if index_is_empty => ComparisonSpec::Uncommitted {
            untracked: *untracked,
        },
        other => other.clone(),
    }
}

/// A review's title before the user names it. A change request's is replaced
/// by the change request's own title once the feature has it. Revisions that
/// are full object ids are shortened, as git does; `default_branch` is the
/// repository's default branch, which a `branch` comparison with no base
/// compares against.
pub fn default_title(spec: &ComparisonSpec, default_branch: Option<&str>) -> String {
    match spec {
        ComparisonSpec::Uncommitted { .. } => "Uncommitted changes".to_owned(),
        ComparisonSpec::Staged => "Staged changes".to_owned(),
        ComparisonSpec::Unstaged { .. } => "Unstaged changes".to_owned(),
        ComparisonSpec::Branch { head, base } => format!(
            "{} against {}",
            shown(head),
            base.as_ref()
                .map(shown)
                .or_else(|| default_branch.map(str::to_owned))
                .unwrap_or_else(|| "the default branch".to_owned())
        ),
        ComparisonSpec::Commit { commit } => format!("Commit {}", shown(commit)),
        ComparisonSpec::Range {
            base,
            head,
            three_dot,
        } => format!(
            "{}{}{}",
            shown(base),
            if *three_dot { "…" } else { ".." },
            match head {
                RangeHead::Rev(head) => shown(head),
                RangeHead::Worktree => "working tree".to_owned(),
            }
        ),
        ComparisonSpec::ChangeRequest(request) => format!("Change request {}", request.number),
        ComparisonSpec::Document { head } => head.display_name().to_owned(),
        ComparisonSpec::DocumentComparison { base, head } => {
            format!("{} → {}", base.display_name(), head.display_name())
        }
        ComparisonSpec::FolderBaseline { root } => {
            let name = path_basename(root);
            if name == "/" {
                "/".to_owned()
            } else {
                format!("{name}/")
            }
        }
        ComparisonSpec::FolderComparison {
            base_root,
            head_root,
        } => format!(
            "{} → {}",
            path_basename(base_root),
            path_basename(head_root)
        ),
    }
}

fn validate_disk_path(path: &str, role: &str) -> DomainResult<()> {
    if path.trim().is_empty() {
        return Err(GitReviewError::InvalidComparison(format!(
            "The {role} needs a path."
        )));
    }
    if path.contains('\0') {
        return Err(GitReviewError::InvalidComparison(format!(
            "The {role} path cannot contain a NUL character."
        )));
    }
    Ok(())
}

fn path_basename(raw: &str) -> &str {
    let trimmed = raw.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() {
        return if trimmed.is_empty() { "" } else { "/" };
    }
    stripped
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(stripped)
}

fn normalize_path_for_eq(raw: &str) -> &str {
    let trimmed = raw.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() && !trimmed.is_empty() {
        "/"
    } else {
        stripped
    }
}

fn same_sides(noun: &str) -> GitReviewError {
    GitReviewError::InvalidComparison(format!(
        "These two sides are the same {noun}, so there is nothing to compare."
    ))
}

/// A revision as a title shows it: a full object id shortened, anything else
/// as typed.
fn shown(rev: &RevSpec) -> String {
    CommitId::parse(rev.as_str())
        .map_or_else(|_| rev.as_str().to_owned(), |id| id.short().to_owned())
}

/// A branch's own name whichever way it is reached: `main` for
/// `refs/heads/main` and for `refs/remotes/origin/main`. `None` for a ref
/// that is not a branch.
fn branch_name(name: &RefName) -> Option<&str> {
    if name.is_local_branch() {
        Some(name.short())
    } else if name.is_remote_branch() {
        let short = name.short();
        Some(short.split_once('/').map_or(short, |(_, branch)| branch))
    } else {
        None
    }
}
