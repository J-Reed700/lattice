//! Which paths the repository's ignore rules leave out.
//!
//! The same exclude stack the untracked-file walk uses (`gix`'s `excludes`,
//! which `dirwalk` builds with the same source): `.gitignore` files at every
//! level read from the worktree without following symlinks and falling back to
//! the staged copy, `.git/info/exclude`, and `core.excludesFile` (or the XDG
//! default). One stack answers every path of a call, so the `.gitignore` of a
//! folder is read once however many paths lie in it. Nothing is written.
//!
//! Two rules sit on top of the patterns, as in git. A path with an entry in the
//! index is tracked, and tracked files are never ignored, whatever pattern
//! matches them. And a folder is asked about as a folder, since a pattern
//! such as `build/` matches folders only; a folder that holds tracked files is
//! not ignored either.

use crate::error::read_failed;
use crate::ids::path_bytes;
use crate::repo::GixRepository;
use crate::worktree::Files;
use gix::bstr::ByteSlice;
use gix::worktree::stack::state::ignore::Source;
use lattice_core::domain::git_review::RepoPath;
use lattice_core::shared::error::Result;

pub(crate) fn of(repo: &GixRepository, paths: &[RepoPath]) -> Result<Vec<bool>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let handle = repo.handle();
    let files = Files::new(&repo.root, &handle)?;
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the repository's ignore rules", err))?;
    let mut stack = handle
        .excludes(&index, None, Source::WorktreeThenIdMappingIfNotSkipped)
        .map_err(|err| read_failed("the repository's ignore rules", err))?
        .detach();
    paths
        .iter()
        .map(|path| -> Result<bool> {
            // A path through a symlink out of the folder is not looked into:
            // no ignore file of whatever it leads to is read for it.
            if !files.within(path.as_str()) {
                return Ok(false);
            }
            let folder = files.is_folder(path.as_str());
            let tracked = if folder {
                let prefix = format!("{}/", path.as_str());
                index
                    .prefixed_entries_range(prefix.as_bytes().as_bstr())
                    .is_some()
            } else {
                index.entry_range(path_bytes(path)).is_some()
            };
            if tracked {
                return Ok(false);
            }
            let mode = folder.then_some(gix::index::entry::Mode::DIR);
            let platform = stack
                .at_entry(path_bytes(path), mode, &handle.objects)
                .map_err(|err| read_failed("the repository's ignore rules", err))?;
            Ok(platform.is_excluded())
        })
        .collect()
}
