//! One opened repository, and everything Review asks of it (design §5.3).
//!
//! A session resolves a comparison to the two sides it reads (§6.4), builds a
//! round's file list with the stats it can afford, serves a file's diff
//! through a bounded cache, and reads the versions a refresh re-anchors
//! against. All of it is synchronous, disk- and CPU-bound work: callers run
//! it on the blocking pool.
//!
//! The session decides nothing a rule decides. Which comparisons are valid,
//! which files count as generated, how an anchor moves: those are the
//! domain's, called from here with what the repository answered.

use super::diff_cache::DiffCache;
use super::errors::{folder_missing, no_folder};
use super::fingerprint::{SnapshotFingerprint, Sources};
use super::forge::RemoteVersions;
use super::kept::KeptTexts;
use lattice_core::application::ports::git_repository::{
    ChangeOptions, ChangeSet, CommitRange, FileChangeRecord, FingerprintOptions, GitOpenerPort,
    GitRepositoryPort, PathAttributes, RepoFingerprint, TreeSource, WorktreeFingerprint,
};
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::filter::GlobMatcher;
use lattice_core::domain::git_review::generated::classify;
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, FileChange, FileMode, HeadKind, HeadState, LineStats, ObjectFormat,
    RefName, RepoPath, RevSpec,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::Result;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod content;
mod resolve;

/// Commits counted when saying how many are new.
pub const NEW_COMMIT_COUNT_LIMIT: usize = 1_000;

/// A comparison resolved against the repository as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub base: TreeSource,
    pub head: TreeSource,
    /// The commit the base is, when it is one (the merge base for a branch).
    pub base_commit: Option<CommitId>,
    pub merge_base: Option<CommitId>,
    pub head_kind: HeadKind,
    /// The commit the head names; for an index or on-disk head, the one `HEAD`
    /// is at (`None` when unborn).
    pub head_commit: Option<CommitId>,
}

impl Resolved {
    fn committed(base: Option<CommitId>, merge_base: Option<CommitId>, head: CommitId) -> Self {
        Self {
            base: tree_of(base.as_ref()),
            head: TreeSource::Commit(head.clone()),
            base_commit: base,
            merge_base,
            head_kind: HeadKind::Commit,
            head_commit: Some(head),
        }
    }

    fn staged(at_head: Option<CommitId>) -> Self {
        Self {
            base: tree_of(at_head.as_ref()),
            head: TreeSource::Index,
            base_commit: at_head.clone(),
            merge_base: None,
            head_kind: HeadKind::Index,
            head_commit: at_head,
        }
    }

    fn on_disk(
        untracked: bool,
        base: TreeSource,
        base_commit: Option<CommitId>,
        merge_base: Option<CommitId>,
        at_head: Option<CommitId>,
    ) -> Self {
        Self {
            base,
            head: TreeSource::Worktree { untracked },
            base_commit,
            merge_base,
            head_kind: HeadKind::Worktree,
            head_commit: at_head,
        }
    }

    pub fn sources(&self) -> Sources {
        Sources {
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }

    /// The options a fingerprint of this comparison needs: the staged files
    /// when either side reads them, the files on disk when the head is them.
    fn fingerprint_options(&self) -> FingerprintOptions {
        FingerprintOptions {
            index: matches!(self.base, TreeSource::Index)
                || matches!(self.head, TreeSource::Index | TreeSource::Worktree { .. }),
            worktree: match self.head {
                TreeSource::Worktree { untracked } => Some(WorktreeFingerprint { untracked }),
                _ => None,
            },
        }
    }
}

fn tree_of(commit: Option<&CommitId>) -> TreeSource {
    commit.map_or(TreeSource::Empty, |commit| {
        TreeSource::Commit(commit.clone())
    })
}

/// What a repository is, as the page that opens it shows.
pub struct Described {
    pub head: HeadState,
    /// `origin/HEAD`'s target, else `main`, else `master`.
    pub default_branch: Option<RefName>,
    pub object_format: ObjectFormat,
}

/// A round's files as the repository listed them, before anything is read.
pub struct BuiltSnapshot {
    pub files: Vec<FileChange>,
    /// A bound cut the change set (files, or untracked files).
    pub truncated: bool,
}

/// A comparison resolved and read: what the round holds.
pub struct Captured {
    pub resolved: Resolved,
    pub fingerprint: SnapshotFingerprint,
    pub files: Vec<FileChange>,
    /// A bound cut the change set (files, or untracked files).
    pub truncated: bool,
    /// The default branch as the title of a `branch` review names it.
    pub default_branch: Option<String>,
}

/// What reading a file's two versions told about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measured {
    /// `None` for a binary file.
    pub stats: Option<LineStats>,
    pub whitespace_only: Option<bool>,
    pub binary: bool,
}

pub struct ReviewSession {
    /// `None` for a change request reviewed without a clone: it is read
    /// through `remote` alone, and whatever needs git says so (`git`).
    repository: Option<Arc<dyn GitRepositoryPort>>,
    diff: Arc<dyn TextDiffPort>,
    cache: Arc<DiffCache>,
    /// Versions of files from the index or from disk that the review kept
    /// (`kept`): read from here, as the round recorded them, where those
    /// sources can no longer give them. Empty unless the caller asked.
    kept: KeptTexts,
    /// Where a commit's file is read when the repository doesn't have it: the
    /// code host of a linked change request (`forge::sources`).
    remote: Option<Arc<dyn RemoteVersions>>,
}

impl ReviewSession {
    /// Opens the repository containing `path`.
    pub fn open(
        opener: &dyn GitOpenerPort,
        path: &Path,
        diff: Arc<dyn TextDiffPort>,
        cache: Arc<DiffCache>,
    ) -> Result<Self> {
        if !path.is_dir() {
            return Err(folder_missing(&path.to_string_lossy()));
        }
        Ok(Self {
            repository: Some(opener.open(path)?),
            diff,
            cache,
            kept: KeptTexts::default(),
            remote: None,
        })
    }

    /// This repository, reading from `remote` what it doesn't have. Cheap: it
    /// shares the handle, the differ and the cache.
    pub fn with_remote(&self, remote: Arc<dyn RemoteVersions>) -> Self {
        Self {
            repository: self.repository.clone(),
            diff: Arc::clone(&self.diff),
            cache: Arc::clone(&self.cache),
            kept: self.kept.clone(),
            remote: Some(remote),
        }
    }

    /// A session with no repository at all: a change request reviewed without
    /// a clone, read through `remote` alone.
    pub fn remote_only(
        diff: Arc<dyn TextDiffPort>,
        cache: Arc<DiffCache>,
        remote: Arc<dyn RemoteVersions>,
    ) -> Self {
        Self {
            repository: None,
            diff,
            cache,
            kept: KeptTexts::default(),
            remote: Some(remote),
        }
    }

    /// A session with no repository and no remote, reading solely from `kept`
    /// texts (for non-Git document and folder reviews).
    pub fn kept_only(
        diff: Arc<dyn TextDiffPort>,
        cache: Arc<DiffCache>,
        kept: KeptTexts,
    ) -> Self {
        Self {
            repository: None,
            diff,
            cache,
            kept,
            remote: None,
        }
    }

    /// This repository, read with `kept` as the versions the review kept of
    /// files git does not hold. Cheap: it shares the handle, the differ and
    /// the cache.
    pub fn with_kept(&self, kept: KeptTexts) -> Self {
        Self {
            repository: self.repository.clone(),
            diff: Arc::clone(&self.diff),
            cache: Arc::clone(&self.cache),
            kept,
            remote: self.remote.clone(),
        }
    }

    /// The folder the repository is in; `None` when the review has no folder.
    pub fn root(&self) -> Option<&Path> {
        self.repository.as_ref().map(|git| git.root())
    }

    /// The repository, for what only git can answer (history, blame, refs,
    /// the staged files and the files on disk): refused, in words for the
    /// person, when the review has no folder.
    pub fn git(&self) -> Result<&dyn GitRepositoryPort> {
        self.repository.as_deref().ok_or_else(no_folder)
    }

    /// What the repository is, for the page that opens it.
    pub fn describe(&self) -> Result<Described> {
        let git = self.git()?;
        Ok(Described {
            head: git.head()?,
            default_branch: git.default_branch()?,
            object_format: git.object_format(),
        })
    }

    /// Resolves `asked` and reads the round it makes. The fingerprint is taken
    /// before the files are listed, so an edit made meanwhile shows as the
    /// repository having moved on rather than going unseen.
    pub fn capture(
        &self,
        asked: &ComparisonSpec,
        default_base: Option<&RevSpec>,
        generated: &dyn GlobMatcher,
        budget: Duration,
    ) -> Result<Captured> {
        let resolved = self.resolve(asked, default_base)?;
        let fingerprint = self.fingerprint(&resolved)?;
        let BuiltSnapshot { files, truncated } =
            self.build_snapshot(&resolved, generated, budget)?;
        Ok(Captured {
            resolved,
            fingerprint,
            files,
            truncated,
            default_branch: self.default_branch_label(default_base),
        })
    }

    /// The round's files: what changed between the sides, each with the
    /// attributes git knows (generated, binary), and as many stats as
    /// `budget` of wall-clock time buys. The rest get theirs when first
    /// diffed.
    pub fn build_snapshot(
        &self,
        resolved: &Resolved,
        generated: &dyn GlobMatcher,
        budget: Duration,
    ) -> Result<BuiltSnapshot> {
        let ChangeSet {
            files,
            truncated,
            untracked_truncated,
        } = self
            .git()?
            .changes(&resolved.base, &resolved.head, &ChangeOptions::default())?;
        // One lookup for the whole round: asking a path at a time would load
        // the staged files and every `.gitattributes` again for each file.
        let paths: Vec<RepoPath> = files.iter().map(|record| record.path.clone()).collect();
        let attributes = self.attributes_for(&paths);
        let mut files: Vec<FileChange> = files
            .into_iter()
            .zip(attributes)
            .map(|(record, attributes)| file_change(record, attributes, generated))
            .collect();
        let sources = resolved.sources();
        let started = Instant::now();
        for file in &mut files {
            if started.elapsed() >= budget {
                break;
            }
            if file.generated.is_some() || file.binary || is_submodule(file) {
                continue;
            }
            match self.measure(&sources, file) {
                Ok(Some(measured)) => {
                    file.stats = measured.stats;
                    file.whitespace_only = measured.whitespace_only;
                    file.binary = file.binary || measured.binary;
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(path = %file.path, %error, "Left a file's stats for its first diff");
                }
            }
        }
        Ok(BuiltSnapshot {
            files,
            truncated: truncated || untracked_truncated,
        })
    }

    /// What `.gitattributes` says about each of `paths`, in order. A path
    /// whose attributes can't be read is treated as an ordinary text file
    /// rather than failing the round it is in.
    fn attributes_for(&self, paths: &[RepoPath]) -> Vec<PathAttributes> {
        // A review with no folder has no `.gitattributes` to read.
        let Some(git) = self.repository.as_deref() else {
            return paths.iter().map(|_| ordinary_attributes()).collect();
        };
        let mut found = git.attributes_for(paths).into_iter();
        paths
            .iter()
            .map(|path| match found.next() {
                Some(Ok(attributes)) => attributes,
                Some(Err(error)) => {
                    tracing::debug!(%path, %error, "Could not read a path's attributes");
                    ordinary_attributes()
                }
                None => ordinary_attributes(),
            })
            .collect()
    }

    /// What `.gitattributes` says about a path, as [`Self::attributes_for`]
    /// says it.
    pub(super) fn attributes(&self, path: &RepoPath) -> PathAttributes {
        // A review with no folder has no `.gitattributes` to read.
        let Some(git) = self.repository.as_deref() else {
            return ordinary_attributes();
        };
        git.attributes(path).unwrap_or_else(|error| {
            tracing::debug!(%path, %error, "Could not read a path's attributes");
            ordinary_attributes()
        })
    }

    /// What the round `resolved` is, with the digests that tell later whether
    /// the repository has moved on from it.
    pub fn fingerprint(&self, resolved: &Resolved) -> Result<SnapshotFingerprint> {
        let options = resolved.fingerprint_options();
        // A round of two commits depends on nothing the repository's
        // fingerprint reads (the staged and on-disk files, and the refs a
        // review does not use), so it is not asked.
        let parts = if options.index || options.worktree.is_some() {
            self.git()?.fingerprint(&options)?
        } else {
            RepoFingerprint::default()
        };
        Ok(SnapshotFingerprint {
            base: resolved.base.clone(),
            head: resolved.head.clone(),
            head_commit: resolved.head_commit.clone(),
            index: parts.index,
            worktree: parts.worktree,
        })
    }

    /// How many commits are reachable from `now` and not from `before`, up to
    /// [`NEW_COMMIT_COUNT_LIMIT`].
    pub fn commits_since(&self, before: &CommitId, now: &CommitId) -> Result<u32> {
        let range = CommitRange {
            head: now.clone(),
            exclude: vec![before.clone()],
        };
        let commits = self.git()?.commits(&range, None, NEW_COMMIT_COUNT_LIMIT)?;
        Ok(u32::try_from(commits.len()).unwrap_or(u32::MAX))
    }
}

/// A changed path as a round lists it, with what its attributes say.
fn file_change(
    record: FileChangeRecord,
    attributes: PathAttributes,
    generated: &dyn GlobMatcher,
) -> FileChange {
    FileChange {
        generated: classify(&record.path, attributes.generated, generated),
        binary: !attributes.diff,
        language: language_for(record.path.as_str()),
        stats: None,
        whitespace_only: None,
        path: record.path,
        old_path: record.old_path,
        status: record.status,
        old: record.old,
        new: record.new,
    }
}

/// A path with no attribute of note: text, not generated, not tracked by LFS.
const fn ordinary_attributes() -> PathAttributes {
    PathAttributes {
        generated: None,
        diff: true,
        lfs: false,
    }
}

pub(super) fn is_submodule(file: &FileChange) -> bool {
    [&file.old, &file.new]
        .into_iter()
        .flatten()
        .any(|blob| blob.mode == FileMode::Submodule)
}
