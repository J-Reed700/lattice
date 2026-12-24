//! Native close/quit must let the renderer finish repository writes first.
use parking_lot::Mutex;
use std::time::Duration;
use tauri::{Emitter, Listener, Manager};

#[cfg(target_os = "macos")]
#[path = "renderer_shutdown_macos.rs"]
mod macos;

/// Bounded UI acknowledgment deadline so a hung or unresponsive renderer
/// cannot permanently wedge app quit or OS logout/shutdown.
const RENDERER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeferRequest {
    /// Renderer is not ready or has already approved exit; proceed immediately.
    Proceed,
    /// Freshly opened shutdown request; caller must emit to renderer and arm a
    /// bounded fallback deadline.
    New(u64),
    /// Request `id` is already awaiting renderer acknowledgment; caller may
    /// re-emit without spawning a duplicate deadline timer.
    AlreadyPending(u64),
}

#[derive(Default)]
struct ShutdownState {
    ready: bool,
    approved: bool,
    next_id: u64,
    pending: Option<u64>,
}

impl ShutdownState {
    fn request(&mut self) -> DeferRequest {
        if !self.ready || self.approved {
            return DeferRequest::Proceed;
        }
        if let Some(id) = self.pending {
            return DeferRequest::AlreadyPending(id);
        }
        self.next_id += 1;
        self.pending = Some(self.next_id);
        DeferRequest::New(self.next_id)
    }

    fn respond(&mut self, id: u64, saved: bool) -> Option<bool> {
        if self.pending != Some(id) {
            return None;
        }
        self.pending = None;
        self.approved = saved;
        Some(saved)
    }

    /// Resets readiness when the main webview reloads or its content process
    /// terminates. Returns `true` if a quit request was waiting on that dead
    /// renderer, so the caller can let the quit proceed.
    fn mark_unready(&mut self) -> bool {
        self.ready = false;
        self.pending.take().is_some()
    }

    /// Clears readiness and pending state when IPC delivery of `id` fails so
    /// the caller lets shutdown proceed instead of wedging with `prevent_exit`.
    fn on_emit_failed(&mut self, id: u64) {
        if self.pending == Some(id) {
            self.pending = None;
        }
        self.ready = false;
    }

    /// Expires a pending shutdown request whose acknowledgment deadline elapsed.
    /// Returns `true` only if `id` is still the active pending request; stale
    /// timers from answered, cancelled, or superseded requests are ignored.
    fn expire_pending(&mut self, id: u64) -> bool {
        if self.pending != Some(id) {
            return false;
        }
        self.pending = None;
        self.ready = false;
        true
    }
}

type State = Mutex<ShutdownState>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    request_id: u64,
    saved: bool,
}

pub fn install(app: &tauri::AppHandle) -> lattice_core::shared::error::Result<()> {
    app.manage(State::default());
    let handle = app.clone();
    app.listen("lattice:renderer-ready", move |_| {
        handle.state::<State>().lock().ready = true;
    });
    let handle = app.clone();
    app.listen("lattice:shutdown-response", move |event| {
        let Ok(response) = serde_json::from_str::<Response>(event.payload()) else {
            return;
        };
        let approved = handle
            .state::<State>()
            .lock()
            .respond(response.request_id, response.saved);
        if approved == Some(true) {
            handle.exit(0);
        } else if approved == Some(false) {
            #[cfg(target_os = "macos")]
            macos::reply(&handle, false);
        }
    });
    #[cfg(target_os = "macos")]
    macos::install(app)?;
    Ok(())
}

/// Called after repository and sidecar shutdown, before leaving the event loop.
pub fn finish_native_termination(_app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    macos::reply(_app, true);
}

/// Called when the main webview navigates or its content process crashes so a
/// subsequent quit cannot deadlock waiting on a renderer that is not mounted.
/// A quit already waiting on the dead renderer is not cancelled: that renderer
/// can no longer save, so the quit is re-issued and, being unready, proceeds.
pub fn mark_unready(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<State>() else {
        return;
    };
    let had_pending = state.lock().mark_unready();
    if had_pending {
        tracing::warn!(
            "Main webview went away while a quit waited on its save; nothing is left to save, so the quit proceeds"
        );
        // Re-enters the normal path: `ExitRequested` -> `defer()` returns false
        // (not ready) -> graceful shutdown -> native termination. Safe from
        // page-load and WebContent callbacks because `exit` posts to the event loop.
        app.exit(0);
    }
}

fn defer_with<E, S>(state: &State, window_present: bool, emit: E, arm_timeout: S) -> bool
where
    E: FnOnce(u64) -> Result<(), String>,
    S: FnOnce(u64),
{
    if !window_present {
        state.lock().mark_unready();
        return false;
    }
    let (id, is_new) = match state.lock().request() {
        DeferRequest::Proceed => return false,
        DeferRequest::New(id) => (id, true),
        DeferRequest::AlreadyPending(id) => (id, false),
    };
    if let Err(error) = emit(id) {
        tracing::error!(
            request_id = id,
            %error,
            "Could not deliver shutdown request to renderer; proceeding with exit"
        );
        state.lock().on_emit_failed(id);
        return false;
    }
    if is_new {
        arm_timeout(id);
    }
    true
}

fn spawn_shutdown_timeout(app: tauri::AppHandle, id: u64) {
    // raw-spawn: bounded renderer quit-acknowledgment deadline; must fire even if the renderer hangs during quit
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(RENDERER_SHUTDOWN_TIMEOUT).await;
        handle_timeout(&app, id);
    });
}

fn handle_timeout(app: &tauri::AppHandle, id: u64) {
    let Some(state) = app.try_state::<State>() else {
        return;
    };
    if !state.lock().expire_pending(id) {
        return;
    }
    tracing::warn!(
        request_id = id,
        timeout_secs = RENDERER_SHUTDOWN_TIMEOUT.as_secs(),
        "Renderer did not acknowledge shutdown before deadline; proceeding with exit"
    );
    // Re-enters ExitRequested -> defer() returns false (not ready) ->
    // graceful_shutdown -> finish_native_termination (replies YES to AppKit).
    app.exit(0);
}

/// Returns true when native destruction must be prevented.
///
/// If the `"main"` webview window is already gone, or if delivering the
/// shutdown event to `"main"` fails, readiness is cleared and shutdown
/// proceeds immediately so the process cannot wedge. Otherwise a bounded
/// acknowledgment timer guarantees that an unresponsive renderer still falls
/// through to graceful shutdown and native termination.
pub fn defer(app: &tauri::AppHandle) -> bool {
    let Some(state) = app.try_state::<State>() else {
        return false;
    };
    let window_present = app.get_webview_window("main").is_some();
    defer_with(
        &state,
        window_present,
        |id| {
            app.emit_to("main", "lattice:shutdown-requested", id)
                .map_err(|error| error.to_string())
        },
        |id| spawn_shutdown_timeout(app.clone(), id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_can_exit_before_the_editor_is_available() {
        assert_eq!(ShutdownState::default().request(), DeferRequest::Proceed);
    }

    #[test]
    fn quit_waits_for_matching_success_and_ignores_stale_replies() {
        let mut state = ShutdownState {
            ready: true,
            ..Default::default()
        };
        let DeferRequest::New(id) = state.request() else {
            panic!("expected new shutdown request");
        };
        assert_eq!(state.request(), DeferRequest::AlreadyPending(id));
        assert_eq!(state.respond(id + 1, true), None);
        assert_eq!(state.respond(id + 1, false), None);
        assert_eq!(state.request(), DeferRequest::AlreadyPending(id));
        assert_eq!(state.respond(id, true), Some(true));
        assert_eq!(state.request(), DeferRequest::Proceed);
    }

    #[test]
    fn failed_save_keeps_app_open_and_allows_retry() {
        let mut state = ShutdownState {
            ready: true,
            ..Default::default()
        };
        let DeferRequest::New(id) = state.request() else {
            panic!("expected new shutdown request");
        };
        assert_eq!(state.respond(id, false), Some(false));
        let DeferRequest::New(retry) = state.request() else {
            panic!("expected fresh retry request");
        };
        assert_ne!(retry, id);
        assert_eq!(state.respond(id, true), None);
        assert_eq!(state.respond(retry, true), Some(true));
    }

    #[test]
    fn reload_or_crash_clears_readiness_and_releases_stranded_quit() {
        let mut state = ShutdownState {
            ready: true,
            ..Default::default()
        };
        let DeferRequest::New(stranded) = state.request() else {
            panic!("expected new shutdown request");
        };
        assert!(state.mark_unready());
        // Stale reply from the previous generation is ignored, and the
        // re-issued quit proceeds because the unmounted webview cannot save.
        assert_eq!(state.respond(stranded, true), None);
        assert_eq!(state.request(), DeferRequest::Proceed);
        assert!(!state.mark_unready());

        state.ready = true;
        let DeferRequest::New(fresh) = state.request() else {
            panic!("expected fresh request after readiness restored");
        };
        assert_ne!(fresh, stranded);
        assert_eq!(state.respond(fresh, true), Some(true));
    }

    #[test]
    fn emit_failure_clears_pending_marks_unready_and_proceeds_immediately() {
        let state = State::new(ShutdownState {
            ready: true,
            ..Default::default()
        });
        let mut armed = false;
        let deferred = defer_with(
            &state,
            true,
            |_| Err("webview ipc channel closed".to_string()),
            |_| armed = true,
        );
        assert!(!deferred, "emit failure must not prevent exit");
        assert!(!armed, "timeout must not be armed when emit fails");
        let guard = state.lock();
        assert!(!guard.ready);
        assert_eq!(guard.pending, None);
    }

    #[test]
    fn timeout_expires_hung_request_and_ignores_answered_or_superseded_requests() {
        let state = State::new(ShutdownState {
            ready: true,
            ..Default::default()
        });
        let mut armed_ids = Vec::new();
        assert!(defer_with(
            &state,
            true,
            |_| Ok(()),
            |id| armed_ids.push(id)
        ));
        assert_eq!(armed_ids, vec![1]);

        // Repeated quit while request 1 is pending re-emits without arming a second timer.
        assert!(defer_with(
            &state,
            true,
            |_| Ok(()),
            |id| armed_ids.push(id)
        ));
        assert_eq!(armed_ids, vec![1]);

        // Stale timer id is ignored.
        assert!(!state.lock().expire_pending(99));
        assert_eq!(state.lock().pending, Some(1));

        // Matching timer expires the hung request and marks unready so quit proceeds.
        assert!(state.lock().expire_pending(1));
        assert_eq!(state.lock().pending, None);
        assert!(!state.lock().ready);
        assert!(!defer_with(
            &state,
            true,
            |_| Ok(()),
            |id| armed_ids.push(id)
        ));

        // If a renderer explicitly cancels a save (`saved = false`), a late timer
        // for that request must not mark the healthy renderer unready.
        state.lock().ready = true;
        assert!(defer_with(
            &state,
            true,
            |_| Ok(()),
            |id| armed_ids.push(id)
        ));
        assert_eq!(armed_ids, vec![1, 2]);
        assert_eq!(state.lock().respond(2, false), Some(false));
        assert!(!state.lock().expire_pending(2));
        assert!(state.lock().ready);
    }
}
