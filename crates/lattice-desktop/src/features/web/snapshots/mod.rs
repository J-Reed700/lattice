//! Frozen web snapshots desktop facade: re-exports [`lattice_web::snapshots`]
//! alongside the Tauri `lattice-snapshot://` custom URL-scheme protocol handler
//! and main-window event attachment.

pub use lattice_web::snapshots::*;
pub mod protocol;

#[cfg(test)]
mod tests;

/// Attach a running Tauri [`tauri::AppHandle`] to `events` so frozen snapshot
/// progress and link clicks are emitted to the main window.
pub fn attach_tauri_events<R: tauri::Runtime>(events: &AppEvents, app: tauri::AppHandle<R>) {
    events.attach_emitter(std::sync::Arc::new(
        move |event: &str, payload: serde_json::Value| {
            use tauri::Emitter;
            if let Err(error) = app.emit_to("main", event, payload) {
                tracing::debug!(%error, event, "Could not publish a web snapshot event");
            }
        },
    ));
}
