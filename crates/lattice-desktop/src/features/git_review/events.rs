//! Telling the page that a review moved (design §6.7).
//!
//! The feature owns the port, so it can say "this changed" without knowing
//! how a window hears it; the app's adapter turns the event into a Tauri
//! event for every window. The port is synchronous and cheap: an emit never
//! waits on anything, so a caller can announce right after a write commits.

use lattice_core::application::contracts::git_review::{ReviewChangedDto, REVIEW_CHANGED_EVENT};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};

/// Where a review's changes are announced.
pub trait ReviewEvents: Send + Sync {
    fn changed(&self, event: &ReviewChangedDto);
}

/// Announces nothing: the service before the app has given it a way to, and
/// tests that are not looking.
pub struct NoEvents;

impl ReviewEvents for NoEvents {
    fn changed(&self, _event: &ReviewChangedDto) {}
}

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
