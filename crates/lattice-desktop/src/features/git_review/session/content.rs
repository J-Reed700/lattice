//! Reading file versions, measuring line stats, and serving cached diffs for
//! a [`ReviewSession`].

use super::{is_submodule, Measured, ReviewSession};
use crate::features::git_review::diff_cache::{DiffKey, FileDiff};
use crate::features::git_review::fingerprint::{is_kept, Sources};
use lattice_core::application::ports::git_repository::{
    BlobSource, FileText, LineEnding, ReadLimits, TreeSource,
};
use lattice_core::domain::git_review::{
    BlobId, BlobRef, CommitId, DiffOptions, FileChange, FileMode, LineMap, LineStats, RepoPath,
    Side, TextDiff,
};
use lattice_core::shared::{AppError, Result};
use std::sync::Arc;

impl ReviewSession {
    /// Reads a file's two versions at the default limit and counts what
    /// changed. `None` when a version is too large to read.
    pub fn measure(&self, sources: &Sources, file: &FileChange) -> Result<Option<Measured>> {
        let base = self.load(&sources.base, file, Side::Base, &ReadLimits::DEFAULT)?;
        let head = self.load(&sources.head, file, Side::Head, &ReadLimits::DEFAULT)?;
        Ok(self.measured(file, &base, &head, None))
    }

    /// What the two versions of `file` say about it: its line counts as the
    /// columns show them (the default options), and whether every change in
    /// it is whitespace (a change the default options ignore, such as
    /// trailing spaces or line endings, still counts). Or that it is binary.
    /// `None` when a version was not read (too large) or the file is a
    /// submodule, which is not entered.
    ///
    /// `shown` is the diff of the two texts under the default options, when
    /// the caller has it already; without it one is made, and it is the only
    /// diff this needs. Whether the changes are all whitespace is one answer
    /// on any diff that has changes (`TextDiff::whitespace_only` does not
    /// depend on the options), and when the default options see no change the
    /// texts differ in nothing but what those options ignore exactly when
    /// they are not the same text.
    pub fn measured(
        &self,
        file: &FileChange,
        base: &Option<FileText>,
        head: &Option<FileText>,
        shown: Option<&TextDiff>,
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
        let made;
        let shown = match shown {
            Some(shown) => shown,
            None => {
                made = self.diff.diff(old, new, &DiffOptions::default());
                &made
            }
        };
        let mode_only =
            matches!((&file.old, &file.new), (Some(old), Some(new)) if old.id == new.id);
        let whitespace_only = if shown.changes.is_empty() {
            old != new
        } else {
            shown.whitespace_only
        };
        Some(Measured {
            stats: Some(LineStats {
                added: shown.added,
                removed: shown.removed,
            }),
            // A change of mode alone changes no line, and is not whitespace.
            whitespace_only: Some(!mode_only && whitespace_only),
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
        let lfs = self.attributes(&file.path).lfs;
        let key = sources.are_kept().then(|| DiffKey {
            old: file.old.as_ref().map(|blob| blob.id.clone()),
            new: file.new.as_ref().map(|blob| blob.id.clone()),
            options: *options,
            extended: limits.max_bytes > ReadLimits::DEFAULT.max_bytes,
            binary: file.binary,
            lfs,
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
            lfs,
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
            // Non-Git review session (no repository and no remote): serve
            // binary metadata directly instead of falling through to git().
            if self.repository.is_none() && self.remote.is_none() {
                if let Some(recorded) = recorded {
                    if file.binary {
                        return Ok(Some(FileText {
                            id: recorded.id.clone(),
                            text: None,
                            binary: true,
                            too_large: false,
                            lossy: false,
                            line_ending: LineEnding::Lf,
                            line_count: 0,
                            size: recorded.size.unwrap_or(0),
                        }));
                    }
                    return Err(AppError::InvalidState(format!(
                        "The stored text for {} is no longer available. Refresh to reload it.",
                        file.path
                    )));
                }
            }
        }
        let text = match self.git().and_then(|git| git.read(&source, limits)) {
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
        self.side_text_within(tree, file, side, &ReadLimits::DEFAULT)
    }

    /// [`Self::side_text`] under `limits`, for a read the person asked to
    /// make past the usual size.
    pub fn side_text_within(
        &self,
        tree: &TreeSource,
        file: &FileChange,
        side: Side,
        limits: &ReadLimits,
    ) -> Option<String> {
        self.load(tree, file, side, limits)
            .ok()
            .flatten()
            .and_then(|text| text.text)
    }

    /// The text of a blob, when it can be had: git's, or else the review's
    /// kept copy of a version git does not hold, or else, for a version that
    /// was a commit's `at`, the host's. A host is asked for a file by commit
    /// and path, not by blob, so what it gives is taken only when it is the
    /// blob asked for.
    pub fn blob_text(&self, blob: &BlobId, at: Option<(&CommitId, &RepoPath)>) -> Option<String> {
        self.git()
            .and_then(|git| git.read(&BlobSource::Blob(blob.clone()), &ReadLimits::DEFAULT))
            .ok()
            .and_then(|text| text.text)
            .or_else(|| self.kept.text(blob).map(str::to_owned))
            .or_else(|| {
                let (commit, path) = at?;
                self.remote
                    .as_ref()?
                    .read(commit, path, &ReadLimits::DEFAULT)
                    .ok()
                    .filter(|text| &text.id == blob)
                    .and_then(|text| text.text)
            })
    }

    /// For each line of `old`, the line of `new` it became, if it survived
    /// with the same content: how it ended (`\r\n`, `\n`, no terminator at
    /// the end of the file) does not count.
    pub fn line_map(&self, old: &str, new: &str) -> LineMap {
        self.diff.line_map(old, new)
    }

    /// `path` as it was at `commit`; `None` when the commit has no file there
    /// (a directory, a submodule or nothing). The repository answers when it
    /// can, the code host otherwise.
    pub fn file_at(
        &self,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<Option<(FileText, bool)>> {
        let entry = match self.git().and_then(|git| git.entry_at(commit, path)) {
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
        let text = self.git()?.read(&BlobSource::Blob(entry.id), limits)?;
        Ok(Some((text, self.attributes(path).lfs)))
    }

    /// The blob `path` has at `commit`; `None` when the commit has no file
    /// there. The repository answers when it can, the code host otherwise,
    /// which names no file mode, so a file it gives is an ordinary one.
    pub fn entry_at(&self, commit: &CommitId, path: &RepoPath) -> Result<Option<BlobRef>> {
        match self.git().and_then(|git| git.entry_at(commit, path)) {
            Ok(entry) => Ok(entry),
            Err(local) => match self.file_at_remote(commit, path, &ReadLimits::DEFAULT) {
                Some(found) => Ok(found?.map(|(text, _)| BlobRef {
                    id: text.id,
                    mode: FileMode::Regular,
                    size: Some(text.size),
                })),
                None => Err(local),
            },
        }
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
