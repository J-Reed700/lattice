//! The refusals the feature raises itself, worded for the person who reads
//! them. A refusal a domain rule raises carries the domain's words instead
//! (`GitReviewError`, mapped to `AppError::InvalidInput` in core).

use lattice_core::domain::git_review::RepoPath;
use lattice_core::shared::AppError;

pub fn review_not_found() -> AppError {
    AppError::NotFound("This review no longer exists.".to_owned())
}

pub fn snapshot_not_found() -> AppError {
    AppError::NotFound("That round of the review no longer exists.".to_owned())
}

pub fn file_not_in_round(path: &RepoPath) -> AppError {
    AppError::NotFound(format!("{path} isn't one of this round's changed files."))
}

pub fn preset_not_found() -> AppError {
    AppError::NotFound("That preset no longer exists.".to_owned())
}

pub fn lens_not_found() -> AppError {
    AppError::NotFound("That review lens no longer exists.".to_owned())
}

/// A review made for a change request needs the code host's API, which PR 3
/// of the build does not have yet.
pub fn needs_code_host() -> AppError {
    AppError::InvalidInput(
        "Linking a pull or merge request needs a code host; add one in Settings → Studio & Review → Code hosts."
            .to_owned(),
    )
}

/// The folder a review was made in is no longer a folder.
pub fn folder_missing(root: &str) -> AppError {
    AppError::NotFound(format!(
        "The folder {root} isn't there any more, so its review can't be read."
    ))
}

/// The review has no folder on disk to read, for what only the folder's
/// repository can say.
pub fn no_folder() -> AppError {
    AppError::InvalidState("This review has no folder on disk to read.".to_owned())
}

/// Data this feature wrote and cannot read back.
pub fn unreadable(what: &str, reason: impl std::fmt::Display) -> AppError {
    AppError::InvalidData(format!(
        "Stored review data is unreadable ({what}): {reason}"
    ))
}
