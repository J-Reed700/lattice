//! Reviews of pull and merge requests (docs/design/2026-12-11-review.md §11).
//!
//! A review can be linked to a change request on a code host the person has
//! added. Then the same page also shows the request's overview and
//! conversation, and every code thread from the host beside the discussions
//! made here. The page has no GitHub or GitLab code paths: what this module
//! hands it is forge-neutral, and what a host lets a review do is a
//! capabilities object.
//!
//! This feature reaches a host only through core's `ForgeRegistryPort` and
//! `ForgePort`, whose adapters the composition root builds; no token is read,
//! kept or shown here beyond the keychain write that saves one.
//!
//! - `hub` — the configured hosts and the registry built from them
//! - `hosts` — adding, testing and removing a host and its token
//! - `projects` — which projects a repository's remotes name, and a project's
//!   change requests
//! - `sources` — where a linked review reads its files: the repository, then
//!   the host's API
//! - `open` — opening a change request as a review
//! - `refresh` — a linked review's next round, and whether the request has
//!   moved on from the latest
//! - `place` and `merge` — where an imported thread sits, and writing the
//!   host's threads into the review's discussions
//! - `sync` — asking the host what is new
//! - `overview` — the request's page: its description, state, checks and
//!   conversation, and pictures fetched for the page
//! - `publish` — everything that reaches the host (publish states, Comment
//!   now, replies, resolving, submitting a review, comments on the request),
//!   kept in files of its own
//! - `avatars`, `refusals`, `linked` — small helpers

mod avatars;
mod block;
mod hosts;
mod hub;
mod linked;
mod merge;
mod open;
mod overview;
mod place;
mod projects;
pub mod publish;
mod refresh;
mod refusals;
mod sources;
mod sync;

pub(super) use hub::ForgeHub;
pub(super) use open::OpenTarget;
pub(super) use sources::{NoRepository, RemoteVersions};

use super::service::GitReviewService;
use lattice_core::application::ports::forge::ForgePort;
use lattice_core::domain::git_review::ForgeHost;
use lattice_core::shared::Result;
use std::sync::Arc;

impl GitReviewService {
    /// The code hosts, or the refusal that this build has none.
    pub(super) fn forge_hub(&self) -> Result<Arc<ForgeHub>> {
        self.forge
            .read()
            .clone()
            .ok_or_else(refusals::no_hosts_in_this_build)
    }

    /// The forge serving `host`, or the refusal that says to add it.
    pub(super) async fn forge_for(&self, host: &ForgeHost) -> Result<Arc<dyn ForgePort>> {
        self.forge_hub()?.forge(&self.database, host).await
    }
}
