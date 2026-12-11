//! The changed files between two sides of a comparison (design §6.5).
//!
//! Each side (a commit, the index, the worktree, nothing) becomes a sorted
//! list of files (`view`); the two lists are merged into added, deleted and
//! changed paths; renames and copies are found among them (`renames`). Two
//! commits are compared by walking their trees together instead (`treediff`),
//! so a change to one file costs the folders on the way to it, not the
//! repository. The result is in tree order, cut at the caller's bounds with
//! the cut reported.
//!
//! Only these settings of the person's git config reach a result:
//! `diff.renames=false` turns rename detection off, `status.showUntrackedFiles=no`
//! hides untracked files, and `core.autocrlf` and `core.ignorecase` act inside
//! gix's own status walk. Everything else is ignored.

use crate::config::Config;
use crate::ids::blob_id;
use crate::limits::SIMILARITY_BYTES;
use crate::renames::{self, Contents, Source};
use crate::repo::GixRepository;
use crate::treediff::{self, Odb};
use crate::view::{self, Entry, Origin, Sorted};
use crate::worktree::{self, Files, Probe, Walked};
use gix::ObjectId;
use lattice_core::application::ports::git_repository::{
    ChangeOptions, ChangeSet, FileChangeRecord, TreeSource,
};
use lattice_core::domain::git_review::{BlobRef, ChangeStatus, FileMode};
use lattice_core::shared::error::Result;
use std::collections::HashSet;

pub(crate) fn changes(
    repo: &GixRepository,
    from: &TreeSource,
    to: &TreeSource,
    options: &ChangeOptions,
) -> Result<ChangeSet> {
    let handle = repo.handle();
    let config = Config::read(&handle);
    let wants_untracked = |source: &TreeSource| {
        matches!(source, TreeSource::Worktree { untracked: true }) && config.untracked
    };
    let reads_worktree = |source: &TreeSource| matches!(source, TreeSource::Worktree { .. });
    let worktree_state = if reads_worktree(from) || reads_worktree(to) {
        let files = Files::new(&repo.root, &handle)?;
        let any_untracked = wants_untracked(from) || wants_untracked(to);
        let walked = worktree::walk(&handle, any_untracked.then_some(options.max_untracked))?;
        Some((files, walked))
    } else {
        None
    };
    let load = |source: &TreeSource| -> Result<Vec<Entry>> {
        match (source, &worktree_state) {
            (TreeSource::Empty, _) => Ok(Vec::new()),
            (TreeSource::Commit(id), _) => view::commit_entries(&handle, id),
            (TreeSource::Index, _) => view::index_entries(&handle, false),
            (TreeSource::Worktree { .. }, Some((files, walked))) => {
                view::worktree_entries(&handle, files, walked, wants_untracked(source))
            }
            // Unreachable: the state is built whenever a side is the worktree.
            (TreeSource::Worktree { .. }, None) => Ok(Vec::new()),
        }
    };
    let untracked_truncated = worktree_state.as_ref().is_some_and(|(_, walked)| {
        walked.untracked_more && (wants_untracked(from) || wants_untracked(to))
    });
    let sorted = match (as_tree(&handle, from)?, as_tree(&handle, to)?) {
        (Some(old), Some(new)) => treediff::between(&mut Odb(&handle), b"", old, new)?,
        _ => Sorted::merge(load(from)?, load(to)?),
    };
    let rename_settings =
        options
            .renames
            .filter(|_| config.renames)
            .map(|rename| renames::Settings {
                similarity: rename.similarity,
                limit: rename.limit,
                copies: rename.copies,
            });
    let mut files = records(&handle, worktree_state.as_ref(), sorted, rename_settings)?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let truncated = files.len() > options.max_files;
    files.truncate(options.max_files);
    Ok(ChangeSet {
        files,
        truncated,
        untracked_truncated,
    })
}

/// A side that is a folder tree in the object store: a commit's, or nothing at
/// all (`Some(None)`). `None` for the index and the worktree.
fn as_tree(handle: &gix::Repository, source: &TreeSource) -> Result<Option<Option<ObjectId>>> {
    Ok(match source {
        TreeSource::Empty => Some(None),
        TreeSource::Commit(id) => Some(Some(view::commit_tree(handle, id)?)),
        TreeSource::Index | TreeSource::Worktree { .. } => None,
    })
}

/// What kind of file a mode is: files (executable or not) are one kind, so a
/// `chmod` is a modification and a file becoming a symlink is a type change.
fn kind(mode: FileMode) -> u8 {
    match mode {
        FileMode::Regular | FileMode::Executable => 0,
        FileMode::Symlink => 1,
        FileMode::Submodule => 2,
    }
}

fn records(
    handle: &gix::Repository,
    worktree_state: Option<&(Files, Walked)>,
    sorted: Sorted,
    rename_settings: Option<renames::Settings>,
) -> Result<Vec<FileChangeRecord>> {
    let Sorted {
        added,
        deleted,
        changed,
    } = sorted;
    let mut out = Vec::new();
    let mut renamed_added: HashSet<usize> = HashSet::new();
    let mut renamed_deleted: HashSet<usize> = HashSet::new();

    if let Some(settings) = rename_settings {
        // Only files that changed their content can be a copy's source; a
        // chmod or a type change has the same file before and after.
        let modified: Vec<&Entry> = changed
            .iter()
            .filter(|(before, after)| kind(before.mode) == 0 && kind(after.mode) == 0)
            .map(|(before, _)| before)
            .collect();
        let added_refs: Vec<&Entry> = added.iter().collect();
        let deleted_refs: Vec<&Entry> = deleted.iter().collect();
        let mut contents = Reader {
            handle,
            worktree: worktree_state.map(|(files, _)| files),
        };
        for pair in renames::detect(
            &added_refs,
            &deleted_refs,
            &modified,
            settings,
            &mut contents,
        ) {
            let Some(new) = added.get(pair.added) else {
                continue;
            };
            let old = match pair.source {
                Source::Deleted(index) => deleted.get(index),
                Source::Modified(index) => modified.get(index).copied(),
            };
            let Some(old) = old else {
                continue;
            };
            let status = if pair.copy {
                ChangeStatus::Copied {
                    similarity: pair.similarity,
                }
            } else {
                ChangeStatus::Renamed {
                    similarity: pair.similarity,
                }
            };
            out.push(FileChangeRecord {
                path: new.path.clone(),
                old_path: Some(old.path.clone()),
                status,
                old: Some(blob(handle, old)?),
                new: Some(blob(handle, new)?),
            });
            renamed_added.insert(pair.added);
            if let (false, Source::Deleted(index)) = (pair.copy, pair.source) {
                renamed_deleted.insert(index);
            }
        }
    }

    for (index, entry) in added.iter().enumerate() {
        if renamed_added.contains(&index) {
            continue;
        }
        out.push(FileChangeRecord {
            path: entry.path.clone(),
            old_path: None,
            status: if entry.mode == FileMode::Submodule {
                ChangeStatus::Submodule
            } else {
                ChangeStatus::Added
            },
            old: None,
            new: Some(blob(handle, entry)?),
        });
    }
    for (index, entry) in deleted.iter().enumerate() {
        if renamed_deleted.contains(&index) {
            continue;
        }
        out.push(FileChangeRecord {
            path: entry.path.clone(),
            old_path: None,
            status: if entry.mode == FileMode::Submodule {
                ChangeStatus::Submodule
            } else {
                ChangeStatus::Deleted
            },
            old: Some(blob(handle, entry)?),
            new: None,
        });
    }
    for (before, after) in &changed {
        let status = match (kind(before.mode), kind(after.mode)) {
            (2, 2) => ChangeStatus::Submodule,
            (a, b) if a == b => ChangeStatus::Modified,
            _ => ChangeStatus::TypeChanged,
        };
        out.push(FileChangeRecord {
            path: after.path.clone(),
            old_path: None,
            status,
            old: Some(blob(handle, before)?),
            new: Some(blob(handle, after)?),
        });
    }
    Ok(out)
}

/// One side of a record: the blob, its mode and, where it isn't a submodule's
/// commit, its size.
fn blob(handle: &gix::Repository, entry: &Entry) -> Result<BlobRef> {
    let size = if entry.mode == FileMode::Submodule {
        None
    } else {
        entry_size(handle, entry)
    };
    Ok(BlobRef {
        id: blob_id(&entry.id)?,
        mode: entry.mode,
        size,
    })
}

/// A file's size: known for worktree files, else read from the object's
/// header, which doesn't decode it. `None` if the header can't be read.
fn entry_size(handle: &gix::Repository, entry: &Entry) -> Option<u64> {
    entry.size.or_else(|| match entry.origin {
        Origin::Odb => handle
            .find_header(entry.id)
            .ok()
            .map(|header| header.size()),
        Origin::Worktree => None,
    })
}

/// Sizes and bytes for rename detection, from the object store or the
/// worktree.
struct Reader<'a> {
    handle: &'a gix::Repository,
    worktree: Option<&'a Files>,
}

impl Contents for Reader<'_> {
    fn size(&mut self, entry: &Entry) -> Option<u64> {
        entry_size(self.handle, entry)
    }

    fn bytes(&mut self, entry: &Entry) -> Option<Vec<u8>> {
        match entry.origin {
            Origin::Odb => {
                let object = self.handle.try_find_object(entry.id).ok()??;
                let mut blob = object.try_into_blob().ok()?;
                (u64::try_from(blob.data.len()).ok()? <= SIMILARITY_BYTES)
                    .then(|| std::mem::take(&mut blob.data))
            }
            Origin::Worktree => {
                let files = self.worktree?;
                match files.probe(entry.path.as_str(), Some(entry.mode)) {
                    Probe::Present(present) => files.bytes(&present, SIMILARITY_BYTES),
                    Probe::Absent | Probe::Outside => None,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
