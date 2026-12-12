//! What `.gitattributes` says about a path.
//!
//! Attributes are read, never acted on: `filter=lfs` is reported so a column
//! can say "LFS pointer", and no filter runs (the repository is opened with
//! none configured, see `repo::lock_down`).

use crate::error::read_failed;
use crate::ids::path_bytes;
use crate::repo::GixRepository;
use gix::attrs::StateRef;
use gix::bstr::ByteSlice;
use gix::worktree::stack::state::attributes::Source;
use lattice_core::application::ports::git_repository::PathAttributes;
use lattice_core::domain::git_review::RepoPath;
use lattice_core::shared::error::Result;

const GENERATED: &str = "linguist-generated";
const DIFF: &str = "diff";
const FILTER: &str = "filter";

pub(crate) fn of(repo: &GixRepository, path: &RepoPath) -> Result<PathAttributes> {
    lookup(&repo.handle(), path)
}

/// The attributes of `path` as the worktree's `.gitattributes` files give them,
/// falling back to the staged copies of files that aren't on disk.
pub(crate) fn lookup(handle: &gix::Repository, path: &RepoPath) -> Result<PathAttributes> {
    let index = handle
        .index_or_empty()
        .map_err(|err| read_failed("the repository's attributes", err))?;
    let mut stack = handle
        .attributes_only(&index, Source::WorktreeThenIdMapping)
        .map_err(|err| read_failed("the repository's attributes", err))?
        .detach();
    let mut outcome = stack.selected_attribute_matches([GENERATED, DIFF, FILTER]);
    let platform = stack
        .at_entry(path_bytes(path), None, &handle.objects)
        .map_err(|err| read_failed("the repository's attributes", err))?;
    platform.matching_attributes(&mut outcome);
    let mut found = PathAttributes {
        generated: None,
        diff: true,
        lfs: false,
    };
    for matched in outcome.iter_selected() {
        let state = matched.assignment.state;
        match matched.assignment.name.as_str() {
            GENERATED => found.generated = generated(state),
            // `-diff`, and the `binary` macro that implies it, unset `diff`.
            // `diff=<driver>` leaves it set: the driver is a program, and none runs.
            DIFF => found.diff = !matches!(state, StateRef::Unset),
            FILTER => {
                found.lfs =
                    matches!(state, StateRef::Value(value) if value.as_bstr().as_bytes() == b"lfs");
            }
            _ => {}
        }
    }
    Ok(found)
}

/// `linguist-generated` set (or `=true`) is true; unset (`-linguist-generated`)
/// or `=false` is an explicit false, which beats the built-in list; any other
/// value counts as set, as linguist reads it.
fn generated(state: StateRef<'_>) -> Option<bool> {
    match state {
        StateRef::Set => Some(true),
        StateRef::Unset => Some(false),
        StateRef::Value(value) => Some(!value.as_bstr().eq_ignore_ascii_case(b"false")),
        StateRef::Unspecified => None,
    }
}
