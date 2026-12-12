//! Finding objects by the ids the port hands in.

use crate::error::{no_commit, read_failed, unrepresentable};
use crate::ids::{hex, object_id};
use gix::ObjectId;
use lattice_core::domain::git_review::{CommitId, RepoPath};
use lattice_core::shared::error::Result;

/// The commit with this id, or the error a missing or wrong-kind object
/// deserves.
pub(crate) fn commit<'r>(repo: &'r gix::Repository, id: &CommitId) -> Result<gix::Commit<'r>> {
    commit_by_oid(repo, object_id(id.as_str())?)
}

pub(crate) fn commit_by_oid(repo: &gix::Repository, oid: ObjectId) -> Result<gix::Commit<'_>> {
    let object = repo
        .try_find_object(oid)
        .map_err(|err| read_failed("a commit", err))?
        .ok_or_else(|| no_commit(&hex(&oid)))?;
    object
        .try_into_commit()
        .map_err(|err| unrepresentable(&format!("{} is not a commit", hex(&oid)), err))
}

/// What a commit has at `path`: the entry's id and mode, or nothing.
pub(crate) fn entry_at(
    handle: &gix::Repository,
    commit: ObjectId,
    path: &RepoPath,
) -> Result<Option<(ObjectId, gix::objs::tree::EntryMode)>> {
    let tree = commit_by_oid(handle, commit)?
        .tree()
        .map_err(|err| read_failed("a commit's files", err))?;
    let entry = tree
        .lookup_entry_by_path(path.as_str())
        .map_err(|err| read_failed(&format!("{path} in {}", hex(&commit)), err))?;
    Ok(entry.map(|entry| (entry.object_id(), entry.mode())))
}
