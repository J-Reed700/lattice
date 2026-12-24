//! Telling the page that a review moved (design §6.7).
//!
//! The engine owns the port, so it can say "this changed" without knowing
//! how a window hears it; the desktop shell's adapter turns the event into a
//! Tauri event for every window. The port is synchronous and cheap: an emit
//! never waits on anything, so a caller can announce right after a write
//! commits.

use lattice_core::application::contracts::git_review::ReviewChangedDto;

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
