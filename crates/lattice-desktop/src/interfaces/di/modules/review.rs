//! Review's adapters: the one place that builds the implementations of the git
//! ports and hands them to the feature as ports.

use crate::features::git_review::di::build;
use crate::features::git_review::service::GitReviewService;
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

/// Review's service, reading repositories with gix and diffing with
/// imara-diff (`lattice-git`).
pub(crate) fn git_review_service(database: Database) -> Arc<GitReviewService> {
    let opener: Arc<dyn GitOpenerPort> = Arc::new(lattice_git::GixOpener::new());
    let diff: Arc<dyn TextDiffPort> = Arc::new(lattice_git::ImaraDiff::new());
    build(database, opener, diff)
}
