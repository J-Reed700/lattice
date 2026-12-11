//! The files that differ between two trees, found by walking both at once.
//!
//! A folder whose id is the same on both sides holds the same files, so it is
//! never opened: comparing two commits that differ in one file reads the
//! folders on the way to that file and nothing else, however many files the
//! repository has. (Flattening both trees first would read every folder of
//! both.)
//!
//! Where the trees come from is a [`Trees`], so the walk is tested against an
//! in-memory store that counts how many folders it was asked for.

use crate::error::read_failed;
use crate::ids::repo_path;
use crate::view::{file_mode, Entry, Origin, Sorted};
use gix::bstr::ByteSlice;
use gix::objs::tree::EntryKind;
use gix::ObjectId;
use lattice_core::shared::error::Result;
use std::collections::{BTreeMap, BTreeSet};

/// One entry of a folder: a file, a link, a submodule or a sub-folder.
#[derive(Debug, Clone)]
pub(crate) struct TreeEntry {
    pub name: Vec<u8>,
    pub kind: EntryKind,
    pub id: ObjectId,
}

/// A store of folders (trees), by id.
pub(crate) trait Trees {
    /// The entries of the tree with this id.
    fn entries(&mut self, tree: &ObjectId) -> Result<Vec<TreeEntry>>;
}

/// The repository's object store.
pub(crate) struct Odb<'r>(pub &'r gix::Repository);

impl Trees for Odb<'_> {
    fn entries(&mut self, tree: &ObjectId) -> Result<Vec<TreeEntry>> {
        let tree = self
            .0
            .find_tree(*tree)
            .map_err(|err| read_failed("a commit's files", err))?;
        let decoded = tree
            .decode()
            .map_err(|err| read_failed("a commit's files", err))?;
        Ok(decoded
            .entries
            .iter()
            .map(|entry| TreeEntry {
                name: entry.filename.to_vec(),
                kind: entry.mode.kind(),
                id: entry.oid.to_owned(),
            })
            .collect())
    }
}

/// The files that differ from `old` to `new` (either may be absent: nothing),
/// each in path order. `prefix` is the folder both trees stand for, as a path
/// without a trailing slash, or empty for a root. A file that is a folder on
/// the other side is deleted or added whole.
pub(crate) fn between(
    trees: &mut impl Trees,
    prefix: &[u8],
    old: Option<ObjectId>,
    new: Option<ObjectId>,
) -> Result<Sorted> {
    let mut sorted = Sorted::default();
    // Folders still to compare, with their path, so a deeply nested tree costs
    // a list and not a stack.
    let mut pending: Vec<(Vec<u8>, Option<ObjectId>, Option<ObjectId>)> = Vec::new();
    if old != new {
        let mut start = prefix.to_vec();
        if !start.is_empty() {
            start.push(b'/');
        }
        pending.push((start, old, new));
    }
    while let Some((folder, old, new)) = pending.pop() {
        let before = by_name(trees, old.as_ref())?;
        let after = by_name(trees, new.as_ref())?;
        let names: BTreeSet<&Vec<u8>> = before.keys().chain(after.keys()).collect();
        for name in names {
            let (was, is) = (before.get(name), after.get(name));
            let was_folder = was.filter(|entry| entry.kind == EntryKind::Tree);
            let is_folder = is.filter(|entry| entry.kind == EntryKind::Tree);
            let (was_id, is_id) = (
                was_folder.map(|entry| entry.id),
                is_folder.map(|entry| entry.id),
            );
            if (was_id.is_some() || is_id.is_some()) && was_id != is_id {
                let mut inside = folder.clone();
                inside.extend_from_slice(name);
                inside.push(b'/');
                pending.push((inside, was_id, is_id));
            }
            let was_file = was.filter(|entry| entry.kind != EntryKind::Tree);
            let is_file = is.filter(|entry| entry.kind != EntryKind::Tree);
            match (was_file, is_file) {
                (Some(was), Some(is)) => {
                    if was.id != is.id || was.kind != is.kind {
                        if let (Some(before), Some(after)) =
                            (entry(&folder, was), entry(&folder, is))
                        {
                            sorted.changed.push((before, after));
                        }
                    }
                }
                (Some(was), None) => sorted.deleted.extend(entry(&folder, was)),
                (None, Some(is)) => sorted.added.extend(entry(&folder, is)),
                (None, None) => {}
            }
        }
    }
    sorted.added.sort_by(|a, b| a.path.cmp(&b.path));
    sorted.deleted.sort_by(|a, b| a.path.cmp(&b.path));
    sorted.changed.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    Ok(sorted)
}

/// Every file under a tree, in path order, with `prefix` in front of its path
/// (as for [`between`]).
pub(crate) fn files(trees: &mut impl Trees, prefix: &[u8], tree: ObjectId) -> Result<Vec<Entry>> {
    Ok(between(trees, prefix, None, Some(tree))?.added)
}

/// A folder's entries by name; an absent folder has none.
fn by_name(
    trees: &mut impl Trees,
    tree: Option<&ObjectId>,
) -> Result<BTreeMap<Vec<u8>, TreeEntry>> {
    let Some(tree) = tree else {
        return Ok(BTreeMap::new());
    };
    Ok(trees
        .entries(tree)?
        .into_iter()
        .map(|entry| (entry.name.clone(), entry))
        .collect())
}

/// The file `entry` is in `folder` (a path ending in a slash, or empty). `None`
/// for a name that can't be shown, which is logged and left out.
fn entry(folder: &[u8], tree_entry: &TreeEntry) -> Option<Entry> {
    let mut path = folder.to_vec();
    path.extend_from_slice(&tree_entry.name);
    let mode = file_mode(tree_entry.kind)?;
    let Some(path) = repo_path(path.as_bstr()) else {
        tracing::warn!(
            "leaving out a path that can't be shown: {}",
            path.to_str_lossy()
        );
        return None;
    };
    Some(Entry {
        path,
        mode,
        id: tree_entry.id,
        size: None,
        origin: Origin::Odb,
    })
}

#[cfg(test)]
mod tests;
