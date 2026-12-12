//! What goes wrong, written for the person reading it.
//!
//! The port speaks `AppError`. Each message here says what happened in the
//! user's terms; gix's own wording is appended only where it helps to find
//! the cause (an unreadable file, a damaged object), never as the sentence.

use lattice_core::shared::error::AppError;
use std::fmt::Display;

pub(crate) fn not_a_repository() -> AppError {
    AppError::InvalidInput("This folder isn't inside a git repository.".to_string())
}

/// The folder to open can't be reached; what went wrong decides which error
/// it is, so a missing folder, a refused one and a file are not all "doesn't
/// exist".
pub(crate) fn folder_error(path: &std::path::Path, err: &std::io::Error) -> AppError {
    use std::io::ErrorKind;
    match err.kind() {
        ErrorKind::NotFound => {
            AppError::NotFound(format!("The folder {} doesn't exist.", path.display()))
        }
        ErrorKind::PermissionDenied => {
            AppError::PermissionDenied(format!("Lattice isn't allowed to open {}.", path.display()))
        }
        ErrorKind::NotADirectory => not_a_folder(path),
        _ => read_failed(&format!("the folder {}", path.display()), err),
    }
}

pub(crate) fn not_a_folder(path: &std::path::Path) -> AppError {
    AppError::InvalidInput(format!("{} isn't a folder.", path.display()))
}

/// The repository's `core.worktree` puts its files somewhere that doesn't
/// hold the folder that was opened.
pub(crate) fn worktree_elsewhere(path: &std::path::Path, root: &std::path::Path) -> AppError {
    AppError::InvalidInput(format!(
        "{} is in a repository whose files are kept in another folder ({}). \
         Open that folder instead.",
        path.display(),
        root.display()
    ))
}

pub(crate) fn bare_repository() -> AppError {
    AppError::InvalidInput("Bare repositories can't be reviewed yet.".to_string())
}

pub(crate) fn unsupported_object_format(format: &str) -> AppError {
    AppError::InvalidInput(format!(
        "Lattice can't read repositories that use the {format} object format yet."
    ))
}

pub(crate) fn no_revision(spec: &str) -> AppError {
    AppError::NotFound(format!("No revision named {spec}."))
}

/// A revision that is a range, or any other thing that isn't one commit.
pub(crate) fn not_one_revision(spec: &str) -> AppError {
    AppError::InvalidInput(format!("{spec} doesn't name one revision."))
}

/// A revision that exists but isn't a commit (a tree, a file) or a tag of one.
pub(crate) fn not_a_commit(spec: &str) -> AppError {
    AppError::InvalidInput(format!("{spec} isn't a commit, or a tag of one."))
}

/// A revision git can't make sense of.
pub(crate) fn bad_revision(spec: &str) -> AppError {
    AppError::InvalidInput(format!("{spec} isn't a revision git understands."))
}

pub(crate) fn ambiguous_revision(spec: &str) -> AppError {
    AppError::InvalidInput(format!(
        "{spec} matches more than one revision. Type more of it, or use its full name."
    ))
}

pub(crate) fn no_commit(id: &str) -> AppError {
    AppError::NotFound(format!(
        "This repository has no commit {id}. It may need to be fetched first."
    ))
}

/// A search through history that was given up on at its bound; the list so far
/// would look complete and isn't.
pub(crate) fn history_too_long(path: &str, scanned: usize) -> AppError {
    AppError::Other(format!(
        "{path}'s history is too long to search: {scanned} commits were looked through \
         without finishing."
    ))
}

pub(crate) fn no_blob(id: &str) -> AppError {
    AppError::NotFound(format!("This repository has no file version {id}."))
}

pub(crate) fn no_file(path: &str) -> AppError {
    AppError::NotFound(format!("{path} isn't in this change."))
}

pub(crate) fn outside_folder(path: &str) -> AppError {
    AppError::PermissionDenied(format!("{path} points outside the repository's folder"))
}

/// A read that failed for a reason the person can't act on beyond "it
/// failed": `what` says what was being read, `cause` is gix's or the
/// filesystem's own words.
pub(crate) fn read_failed(what: &str, cause: impl Display) -> AppError {
    AppError::Other(format!("Couldn't read {what}: {cause}"))
}

/// A value git gave back that Review can't represent (an id of an unexpected
/// length, a path that isn't valid text).
pub(crate) fn unrepresentable(what: &str, cause: impl Display) -> AppError {
    AppError::InvalidData(format!("{what}: {cause}"))
}
