//! Telling the page that a review moved (design §6.7).
//!
//! Re-exports the Tauri-free [`ReviewEvents`] port from [`lattice_review`] and
//! provides the Tauri window-broadcast adapter [`app_events`].

pub use lattice_review::events::{NoEvents, ReviewEvents};

use lattice_core::application::contracts::git_review::{ReviewChangedDto, REVIEW_CHANGED_EVENT};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};

/// Emits `git-review://changed` to every window, so a second window of the
/// same review hears it too.
pub fn app_events<R: Runtime>(app: AppHandle<R>) -> Arc<dyn ReviewEvents> {
    Arc::new(AppEvents { app })
}

struct AppEvents<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> ReviewEvents for AppEvents<R> {
    fn changed(&self, event: &ReviewChangedDto) {
        // A window that is closing or not there yet is no reason to fail the
        // write or the look that found the change.
        if let Err(error) = self.app.emit(REVIEW_CHANGED_EVENT, event) {
            tracing::debug!(%error, review = %event.review_id, "Could not announce a review's change");
        }
    }
}
