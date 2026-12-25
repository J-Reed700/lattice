//! What a person is told when a code host can't be reached for what they
//! asked, written for them (design §11.8). A host's own refusals (no token,
//! no access, a rate limit) come from the adapter in its words; these are the
//! ones the feature raises itself.

use lattice_core::domain::git_review::ForgeHost;
use lattice_core::shared::AppError;

/// The host hasn't been added.
pub fn no_host(host: &ForgeHost) -> AppError {
    AppError::InvalidState(format!(
        "{host} isn't one of your code hosts yet. Add it, with an access token, in Settings, Review, Code hosts."
    ))
}

/// The build has no code hosts at all (nothing wired a registry in).
pub fn no_hosts_in_this_build() -> AppError {
    AppError::InvalidState("Code hosts aren't available here.".to_owned())
}

/// The review is not of a pull or merge request.
pub fn not_linked() -> AppError {
    AppError::InvalidState("This review isn't of a pull or merge request.".to_owned())
}

/// An address that names no change request.
pub fn no_change_request_in(address: &str) -> AppError {
    let shown: String = address.chars().take(120).collect();
    AppError::InvalidInput(format!(
        "{shown} doesn't name a pull or merge request on a host you've added."
    ))
}

/// What the person must do after the host's head moved before a write.
///
/// Its own kind of error, not a `Conflict`: the host answers other writes with
/// conflicts too (a review of someone else's drafts, a 409), and the page
/// offers "Refresh" only for this one.
pub fn head_moved() -> AppError {
    AppError::ConcurrentModification {
        resource: "the change request".to_owned(),
        details: "New commits since this round. Refresh, then submit.".to_owned(),
    }
}
