//! A side of a comparison as a sorted list of files.
//!
//! A commit, the index and the worktree each become the same thing: every
//! trackable path with its mode and the id of its blob. Comparing two sides is
//! then one merge of two sorted lists (`changes`), whatever the sides are.
//! (Two commits are the exception: they are compared folder by folder, without
//! listing either, by `treediff`.)
//!
//! The worktree side starts from the index and is patched by a status walk:
//! files the walk reports as gone are removed, files it reports as different
//! are re-read, and untracked files are added. A file the walk calls clean
//! keeps the id the index holds, so a tree of thousands of files costs a stat
//! each and a read only where something changed.

use crate::error::read_failed;
use crate::ids::repo_path;
use crate::lookup;
use crate::treediff::{self, Odb};
use crate::worktree::{Files, Probe, Tracked, Walked};
use gix::index::entry::{Flags, Stage};
use gix::objs::tree::EntryKind;
use gix::ObjectId;
use lattice_core::domain::git_review::{CommitId, FileMode, RepoPath};
use lattice_core::shared::error::Result;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Where the bytes behind an entry's id can be read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// The object store.
    Odb,
    /// A file in the worktree: its id was computed, the object isn't stored.
    Worktree,
}

/// One path of one side.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub path: RepoPath,
    pub mode: FileMode,
    pub id: ObjectId,
    /// Bytes, when known without reading the object (a worktree file's
    /// length); filled in for the paths that end up in a result.
    pub size: Option<u64>,
    pub origin: Origin,
}

/// The id of a commit's root folder.
pub(crate) fn commit_tree(handle: &gix::Repository, commit: &CommitId) -> Result<ObjectId> {
    lookup::commit(handle, commit)?
        .tree_id()
        .map(gix::Id::detach)
        .map_err(|err| read_failed("a commit's files", err))
}

/// Every file of a commit's tree, in path order. Folders are not entries.
pub(crate) fn commit_entries(handle: &gix::Repository, commit: &CommitId) -> Result<Vec<Entry>> {
    let tree = commit_tree(handle, commit)?;
    treediff::files(&mut Odb(handle), b"", tree)
}

/// Every staged file, in path order. Where a path is in conflict, its "ours"
/// version stands for it. `intent_to_add` says whether files added with
/// `git add -N` (named but not staged) are listed. A sparse index keeps whole
/// folders as single entries; their files are listed from the folder's tree,
/// as the full index would have them.
pub(crate) fn index_entries(handle: &gix::Repository, intent_to_add: bool) -> Result<Vec<Entry>> {
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the staged files", err))?;
    let state: &gix::index::State = &index;
    let mut entries = Vec::with_capacity(state.entries().len());
    for entry in state.entries() {
        if !matches!(entry.stage(), Stage::Unconflicted | Stage::Ours) {
            continue;
        }
        if !intent_to_add && entry.flags.contains(Flags::INTENT_TO_ADD) {
            continue;
        }
        if entry.mode.is_sparse() {
            // A folder the sparse index keeps as one entry: its files are the
            // ones in the tree it names.
            let name = entry.path(state);
            let name: &[u8] = name;
            let folder = name.strip_suffix(b"/").unwrap_or(name);
            entries.extend(treediff::files(&mut Odb(handle), folder, entry.id)?);
            continue;
        }
        let Some(kind) = entry.mode.to_tree_entry_mode().map(|mode| mode.kind()) else {
            continue;
        };
        let Some(mode) = file_mode(kind) else {
            continue;
        };
        let Some(path) = repo_path(entry.path(state)) else {
            tracing::warn!(
                "leaving out a staged path that can't be shown: {}",
                entry.path(state)
            );
            continue;
        };
        entries.push(Entry {
            path,
            mode,
            id: entry.id,
            size: None,
            origin: Origin::Odb,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// Every file on disk that git tracks or would track, in path order: the
/// staged files as the walk found them on disk, plus (if `untracked`) the
/// untracked files the walk listed. A staged file deleted from disk is not in
/// the list.
pub(crate) fn worktree_entries(
    handle: &gix::Repository,
    files: &Files,
    walked: &Walked,
    untracked: bool,
) -> Result<Vec<Entry>> {
    let mut entries: BTreeMap<RepoPath, Entry> = index_entries(handle, true)?
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();
    // A submodule moved to another commit inside its own folder is not a
    // change the status walk reports; the commit it is at is the worktree's.
    for entry in entries
        .values_mut()
        .filter(|entry| entry.mode == FileMode::Submodule)
    {
        if let Some(head) = files.submodule_head(entry.path.as_str()) {
            if head != entry.id {
                entry.id = head;
                entry.origin = Origin::Worktree;
            }
        }
    }
    for (name, tracked) in &walked.tracked {
        let Ok(path) = RepoPath::parse(name) else {
            tracing::warn!("leaving out a path that can't be shown: {name}");
            continue;
        };
        let staged = entries.get(&path).map(|entry| (entry.mode, entry.id));
        match files.probe(&path, staged.map(|(mode, _)| mode)) {
            Probe::Absent => {
                entries.remove(&path);
            }
            // The path leads out of the repository's folder. Nothing outside
            // is opened; the staged file stands for it.
            Probe::Outside => {
                tracing::warn!("{name} leads outside the repository's folder; not reading it");
            }
            Probe::Present(present) => {
                let id = match (tracked, staged) {
                    // Only the mode differs: the bytes are the staged bytes.
                    (Tracked::Differs { content: false }, Some((_, id))) => id,
                    _ => files.id_of(handle, &present)?,
                };
                entries.insert(
                    path.clone(),
                    Entry {
                        path,
                        mode: present.mode,
                        id,
                        size: Some(present.size),
                        origin: Origin::Worktree,
                    },
                );
            }
        }
    }
    let untracked_names: &[String] = if untracked { &walked.untracked } else { &[] };
    for name in untracked_names {
        let Ok(path) = RepoPath::parse(name) else {
            tracing::warn!("leaving out a path that can't be shown: {name}");
            continue;
        };
        if entries.contains_key(&path) {
            continue;
        }
        if let Probe::Present(present) = files.probe(&path, None) {
            let id = files.id_of(handle, &present)?;
            entries.insert(
                path.clone(),
                Entry {
                    path,
                    mode: present.mode,
                    id,
                    size: Some(present.size),
                    origin: Origin::Worktree,
                },
            );
        }
    }
    Ok(entries.into_values().collect())
}

/// A tree entry's kind as a file mode; folders are not files.
pub(crate) fn file_mode(kind: EntryKind) -> Option<FileMode> {
    match kind {
        EntryKind::Tree => None,
        EntryKind::Blob => Some(FileMode::Regular),
        EntryKind::BlobExecutable => Some(FileMode::Executable),
        EntryKind::Link => Some(FileMode::Symlink),
        EntryKind::Commit => Some(FileMode::Submodule),
    }
}

/// Every submodule the index records, with the commit it records.
pub(crate) fn submodules(handle: &gix::Repository) -> Result<Vec<(RepoPath, ObjectId)>> {
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the staged files", err))?;
    let state: &gix::index::State = &index;
    Ok(state
        .entries()
        .iter()
        .filter(|entry| entry.mode.is_submodule())
        .filter(|entry| matches!(entry.stage(), Stage::Unconflicted | Stage::Ours))
        .filter_map(|entry| repo_path(entry.path(state)).map(|path| (path, entry.id)))
        .collect())
}

/// What a sparse index records for `path` inside one of its collapsed folders:
/// the id and mode of the entry in that folder's tree. `None` when no
/// collapsed folder holds the path.
pub(crate) fn sparse_entry_at(
    handle: &gix::Repository,
    path: &RepoPath,
) -> Result<Option<(ObjectId, gix::objs::tree::EntryMode)>> {
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the staged files", err))?;
    let state: &gix::index::State = &index;
    let wanted = path.as_str().as_bytes();
    for entry in state
        .entries()
        .iter()
        .filter(|entry| entry.mode.is_sparse())
    {
        let name = entry.path(state);
        let name: &[u8] = name;
        let folder = name.strip_suffix(b"/").unwrap_or(name);
        let Some(rest) = wanted
            .strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix(b"/"))
        else {
            continue;
        };
        let Ok(rest) = std::str::from_utf8(rest) else {
            continue;
        };
        let tree = handle
            .find_tree(entry.id)
            .map_err(|err| read_failed("a staged folder", err))?;
        let found = tree
            .lookup_entry_by_path(rest)
            .map_err(|err| read_failed(&format!("{path} in the staged folder"), err))?;
        return Ok(found.map(|found| (found.object_id(), found.mode())));
    }
    Ok(None)
}

/// The paths of two sides, sorted into what happened to each.
#[derive(Default)]
pub(crate) struct Sorted {
    pub added: Vec<Entry>,
    pub deleted: Vec<Entry>,
    pub changed: Vec<(Entry, Entry)>,
}

impl Sorted {
    /// Merges two path-ordered lists: a path only in the old one was deleted,
    /// only in the new one added, in both with another blob or mode changed.
    pub(crate) fn merge(old: Vec<Entry>, new: Vec<Entry>) -> Self {
        let mut sorted = Self::default();
        let mut old = old.into_iter().peekable();
        let mut new = new.into_iter().peekable();
        loop {
            let order = match (old.peek(), new.peek()) {
                (None, None) => break,
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(old), Some(new)) => old.path.cmp(&new.path),
            };
            match order {
                Ordering::Less => sorted.deleted.extend(old.next()),
                Ordering::Greater => sorted.added.extend(new.next()),
                Ordering::Equal => {
                    if let (Some(before), Some(after)) = (old.next(), new.next()) {
                        if before.id != after.id || before.mode != after.mode {
                            sorted.changed.push((before, after));
                        }
                    }
                }
            }
        }
        sorted
    }
}
