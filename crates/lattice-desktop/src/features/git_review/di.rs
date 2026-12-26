//! Review's dependency injection.
//!
//! The service is built once, by the composition root, over the adapters it
//! constructs (`interfaces::di::modules::review`): this feature never names
//! the crate that implements the git ports, only the ports.

use super::service::GitReviewService;
use crate::interfaces::di::Container;
use lattice_core::application::ports::git_repository::GitOpenerPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::shared::persistence::Database;
use std::sync::Arc;

/// The service over `database`, reading repositories through `opener` and
/// diffing texts through `diff`.
pub fn build(
    database: Database,
    opener: Arc<dyn GitOpenerPort>,
    diff: Arc<dyn TextDiffPort>,
) -> Arc<GitReviewService> {
    Arc::new(GitReviewService::new(database, opener, diff))
}

/// Review's registrar surface on `Container`.
impl Container {
    pub fn git_review(&self) -> &Arc<GitReviewService> {
        &self.services().git_review
    }
}
