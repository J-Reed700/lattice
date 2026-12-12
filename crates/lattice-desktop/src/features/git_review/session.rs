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

use super::diff_cache::{DiffCache, DiffKey, FileDiff};
use super::errors::{folder_missing, needs_code_host};
use super::fingerprint::{is_kept, SnapshotFingerprint, Sources};
use super::forge::{NoRepository, RemoteVersions};
use super::kept::KeptTexts;
use lattice_core::application::ports::git_repository::{
    BlobSource, ChangeOptions, ChangeSet, CommitRange, FileChangeRecord, FileText,
    FingerprintOptions, GitOpenerPort, GitRepositoryPort, PathAttributes, ReadLimits, TreeSource,
    WorktreeFingerprint,
};
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::comparison::{self, ResolvedHead};
use lattice_core::domain::git_review::filter::GlobMatcher;
use lattice_core::domain::git_review::generated::classify;
use lattice_core::domain::git_review::{
    BlobId, CommitId, ComparisonSpec, DiffOptions, FileChange, FileMode, HeadKind, HeadState,
    LineMap, LineStats, ObjectFormat, RangeHead, RefName, RepoPath, RevSpec, Side,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::{AppError, Result};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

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
    repository: Arc<dyn GitRepositoryPort>,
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
            repository: opener.open(path)?,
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
            repository: Arc::clone(&self.repository),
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
            repository: Arc::new(NoRepository),
            diff,
            cache,
            kept: KeptTexts::default(),
            remote: Some(remote),
        }
    }

    /// This repository, read with `kept` as the versions the review kept of
    /// files git does not hold. Cheap: it shares the handle, the differ and
    /// the cache.
    pub fn with_kept(&self, kept: KeptTexts) -> Self {
        Self {
            repository: Arc::clone(&self.repository),
            diff: Arc::clone(&self.diff),
            cache: Arc::clone(&self.cache),
            kept,
            remote: self.remote.clone(),
        }
    }

    pub fn root(&self) -> &Path {
        self.repository.root()
    }

    /// What the repository is, for the page that opens it.
    pub fn describe(&self) -> Result<Described> {
        Ok(Described {
            head: self.repository.head()?,
            default_branch: self.repository.default_branch()?,
            object_format: self.repository.object_format(),
        })
    }

    /// The commit the default branch is at, when there is a default branch
    /// and it resolves: what refs are counted against.
    pub fn default_commit(&self, chosen: Option<&RevSpec>) -> Option<CommitId> {
        let base = self.default_base(chosen).ok()?;
        self.repository.resolve(&base.spec).ok()
    }

    pub fn repository(&self) -> &dyn GitRepositoryPort {
        self.repository.as_ref()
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
                comparison::effective(asked, self.repository.index_is_empty()?)
            }
            other => other.clone(),
        };
        let at_head = self.repository.head()?.commit().cloned();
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
                let id = self.repository.resolve(commit)?;
                let parent = self
                    .repository
                    .commit(&id)?
                    .summary
                    .parents
                    .into_iter()
                    .next();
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
        let head_id = self.repository.resolve(head)?;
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
        let base_id = self.repository.resolve(&base_spec)?;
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
        let base_id = self.repository.resolve(base)?;
        match head {
            RangeHead::Rev(rev) => {
                let head_id = self.repository.resolve(rev)?;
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
        self.repository.merge_base(base, head)?.ok_or_else(|| {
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
            .repository
            .default_branch()?
            .ok_or_else(no_default_branch)?;
        Ok(DefaultBase {
            spec: RevSpec::parse(detected.as_str())?,
            name: Some(detected),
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

    /// The default branch as a person names it: the repository's own choice
    /// as typed, else the detected one's short name.
    fn default_branch_label(&self, chosen: Option<&RevSpec>) -> Option<String> {
        let base = self.default_base(chosen).ok()?;
        Some(base.name.as_ref().filter(|_| chosen.is_none()).map_or_else(
            || base.spec.as_str().to_owned(),
            |name| name.short().to_owned(),
        ))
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
            .repository
            .changes(&resolved.base, &resolved.head, &ChangeOptions::default())?;
        let mut files: Vec<FileChange> = files
            .into_iter()
            .map(|record| self.file_change(record, generated))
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

    fn file_change(&self, record: FileChangeRecord, generated: &dyn GlobMatcher) -> FileChange {
        let attributes = self.attributes(&record.path);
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

    /// What `.gitattributes` says about a path. A path whose attributes can't
    /// be read is treated as an ordinary text file rather than failing the
    /// round it is in.
    fn attributes(&self, path: &RepoPath) -> PathAttributes {
        self.repository.attributes(path).unwrap_or_else(|error| {
            tracing::debug!(%path, %error, "Could not read a path's attributes");
            PathAttributes {
                generated: None,
                diff: true,
                lfs: false,
            }
        })
    }

    /// Reads a file's two versions at the default limit and counts what
    /// changed. `None` when a version is too large to read.
    pub fn measure(&self, sources: &Sources, file: &FileChange) -> Result<Option<Measured>> {
        let base = self.load(&sources.base, file, Side::Base, &ReadLimits::DEFAULT)?;
        let head = self.load(&sources.head, file, Side::Head, &ReadLimits::DEFAULT)?;
        Ok(self.measured(file, &base, &head))
    }

    /// What the two versions of `file` say about it: its line counts as the
    /// columns show them (the default options), and whether every change in
    /// it is whitespace (found on the exact diff, so a change the default
    /// options ignore, such as trailing spaces or line endings, still counts).
    /// Or that it is binary. `None` when a version was not read (too large)
    /// or the file is a submodule, which is not entered.
    pub fn measured(
        &self,
        file: &FileChange,
        base: &Option<FileText>,
        head: &Option<FileText>,
    ) -> Option<Measured> {
        if is_submodule(file) {
            return None;
        }
        if [base, head]
            .into_iter()
            .any(|side| side.as_ref().is_some_and(|side| side.binary))
        {
            return Some(Measured {
                stats: None,
                whitespace_only: None,
                binary: true,
            });
        }
        // A version that is there but unread (too large) leaves nothing to count.
        let (old, new) = texts(base, head)?;
        let shown = self.diff.diff(old, new, &DiffOptions::default());
        let exact = self.diff.diff(old, new, &DiffOptions::EXACT);
        let mode_only =
            matches!((&file.old, &file.new), (Some(old), Some(new)) if old.id == new.id);
        Some(Measured {
            stats: Some(LineStats {
                added: shown.added,
                removed: shown.removed,
            }),
            // A change of mode alone changes no line, and is not whitespace.
            whitespace_only: Some(!mode_only && exact.whitespace_only),
            binary: false,
        })
    }

    /// A file's two versions and the diff between them, from the cache when
    /// both sides are ones git keeps.
    pub fn file_diff(
        &self,
        sources: &Sources,
        file: &FileChange,
        options: &DiffOptions,
        limits: &ReadLimits,
    ) -> Result<Arc<FileDiff>> {
        let key = sources.are_kept().then(|| DiffKey {
            old: file.old.as_ref().map(|blob| blob.id.clone()),
            new: file.new.as_ref().map(|blob| blob.id.clone()),
            options: *options,
            extended: limits.max_bytes > ReadLimits::DEFAULT.max_bytes,
            binary: file.binary,
        });
        if let Some(hit) = key.as_ref().and_then(|key| self.cache.get(key)) {
            return Ok(hit);
        }
        let mut base = self.load(&sources.base, file, Side::Base, limits)?;
        let mut head = self.load(&sources.head, file, Side::Head, limits)?;
        if file.binary {
            // `-diff` and `binary` in `.gitattributes` say the file is not
            // text whatever its bytes look like (design §6.5): both versions
            // show their sizes only, and nothing is diffed.
            base = base.map(as_binary);
            head = head.map(as_binary);
        }
        let diff = texts(&base, &head)
            .map(|(old, new)| self.diff.diff(old, new, options))
            .unwrap_or_default();
        let diff = Arc::new(FileDiff {
            base,
            head,
            lfs: self.attributes(&file.path).lfs,
            diff,
        });
        if let Some(key) = key {
            self.cache.insert(key, Arc::clone(&diff));
        }
        Ok(diff)
    }

    /// One side of a file, read from where the side's files are; `None` when
    /// the file has no such side (or it is a submodule, which is not entered).
    ///
    /// A round is pinned (design §4.3): the staged files and the files on disk
    /// can change after it, so what is read from them must be the version the
    /// round recorded (the same id), or the read is refused rather than shown
    /// as the round's.
    fn load(
        &self,
        tree: &TreeSource,
        file: &FileChange,
        side: Side,
        limits: &ReadLimits,
    ) -> Result<Option<FileText>> {
        let Some(source) = blob_source(tree, file, side) else {
            return Ok(None);
        };
        // The version the round recorded, kept: it is exactly that version
        // whatever has happened to the files since.
        if !is_kept(tree) {
            let recorded = file.blob_on(side);
            if let Some(version) = recorded.and_then(|recorded| self.kept.file_text(&recorded.id)) {
                return Ok(Some(version));
            }
        }
        let text = match self.repository.read(&source, limits) {
            Ok(text) => text,
            // The commit isn't in the repository (it was never fetched, or
            // there is none): its host has it.
            Err(local) => match self.read_remote(tree, file, side, limits) {
                Some(remote) => remote?,
                None => return Err(local),
            },
        };
        let moved_on = !is_kept(tree)
            && file
                .blob_on(side)
                .is_some_and(|recorded| recorded.id != text.id);
        if moved_on {
            return Err(AppError::InvalidState(format!(
                "{} changed after this round. Refresh to see it as it is now.",
                file.path
            )));
        }
        Ok(Some(text))
    }

    /// One side of a file from the code host, when the side is a commit and
    /// the session has a host to ask.
    fn read_remote(
        &self,
        tree: &TreeSource,
        file: &FileChange,
        side: Side,
        limits: &ReadLimits,
    ) -> Option<Result<FileText>> {
        let remote = self.remote.as_ref()?;
        let TreeSource::Commit(commit) = tree else {
            return None;
        };
        Some(remote.read(commit, file.path_on(side), limits))
    }

    /// A side's text when it can be had: `None` for a file that is absent,
    /// binary, too large or unreadable, which re-anchoring treats alike.
    pub fn side_text(&self, tree: &TreeSource, file: &FileChange, side: Side) -> Option<String> {
        self.load(tree, file, side, &ReadLimits::DEFAULT)
            .ok()
            .flatten()
            .and_then(|text| text.text)
    }

    /// The text of a blob, when it can be had: git's, or else the review's
    /// kept copy of a version git does not hold.
    pub fn blob_text(&self, blob: &BlobId) -> Option<String> {
        self.repository
            .read(&BlobSource::Blob(blob.clone()), &ReadLimits::DEFAULT)
            .ok()
            .and_then(|text| text.text)
            .or_else(|| self.kept.text(blob).map(str::to_owned))
    }

    /// For each line of `old`, the line of `new` it became, if it survived
    /// with the same content: how it ended (`\r\n`, `\n`, no terminator at
    /// the end of the file) does not count.
    pub fn line_map(&self, old: &str, new: &str) -> LineMap {
        self.diff.line_map(old, new)
    }

    /// `path` as it was at `commit`; `None` when the commit has no file there
    /// (a directory, a submodule or nothing).
    pub fn file_at(
        &self,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<Option<(FileText, bool)>> {
        let entry = match self.repository.entry_at(commit, path) {
            Ok(entry) => entry,
            Err(local) => {
                return self
                    .file_at_remote(commit, path, limits)
                    .unwrap_or(Err(local))
            }
        };
        let Some(entry) = entry else {
            return Ok(None);
        };
        let text = self.repository.read(&BlobSource::Blob(entry.id), limits)?;
        Ok(Some((text, self.attributes(path).lfs)))
    }

    /// `path` at `commit` from the code host, when the session has one. A file
    /// the host says isn't there is no file, as it is for the repository.
    fn file_at_remote(
        &self,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Option<Result<Option<(FileText, bool)>>> {
        let remote = self.remote.as_ref()?;
        Some(match remote.read(commit, path, limits) {
            // A host has no LFS attributes to say, so the file reads as itself.
            Ok(text) => Ok(Some((text, false))),
            Err(AppError::HttpStatus { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        })
    }

    /// What the round `resolved` is, with the digests that tell later whether
    /// the repository has moved on from it.
    pub fn fingerprint(&self, resolved: &Resolved) -> Result<SnapshotFingerprint> {
        let parts = self
            .repository
            .fingerprint(&resolved.fingerprint_options())?;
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
        let commits = self
            .repository
            .commits(&range, None, NEW_COMMIT_COUNT_LIMIT)?;
        Ok(u32::try_from(commits.len()).unwrap_or(u32::MAX))
    }
}

/// A version that is not shown as text: its size and line ending stay, its
/// text goes.
fn as_binary(version: FileText) -> FileText {
    FileText {
        text: None,
        binary: true,
        ..version
    }
}

fn is_submodule(file: &FileChange) -> bool {
    [&file.old, &file.new]
        .into_iter()
        .flatten()
        .any(|blob| blob.mode == FileMode::Submodule)
}

/// Where one side of a file is read from, given where the side's files are.
fn blob_source(tree: &TreeSource, file: &FileChange, side: Side) -> Option<BlobSource> {
    let blob = file.blob_on(side)?;
    if blob.mode == FileMode::Submodule {
        return None;
    }
    let path = file.path_on(side).clone();
    match tree {
        TreeSource::Empty => None,
        TreeSource::Commit(_) => Some(BlobSource::Blob(blob.id.clone())),
        TreeSource::Index => Some(BlobSource::IndexEntry(path)),
        TreeSource::Worktree { .. } => Some(BlobSource::WorktreeFile(path)),
    }
}

/// The two texts to diff: a side that is absent is empty, and a side that is
/// there but unread (binary, too large) leaves nothing to diff.
fn texts<'a>(base: &'a Option<FileText>, head: &'a Option<FileText>) -> Option<(&'a str, &'a str)> {
    let side = |side: &'a Option<FileText>| match side {
        None => Some(""),
        Some(file) => file.text.as_deref(),
    };
    Some((side(base)?, side(head)?))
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
