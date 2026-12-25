//! Native close/quit must let the renderer finish repository writes first.
use parking_lot::Mutex;
use std::time::Duration;
use tauri::{Emitter, Listener, Manager};

#[cfg(target_os = "macos")]
#[path = "renderer_shutdown_macos.rs"]
mod macos;

/// How long the renderer has to say it received a quit request. A renderer
/// that handles no event for this long is hung, and must not wedge app quit or
/// OS logout. It bounds receipt only: once received, the save takes as long as
/// it needs, and the person can cancel it.
const ACKNOWLEDGE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeferRequest {
    /// Renderer is not ready or has already approved exit; proceed immediately.
    Proceed,
    /// Freshly opened shutdown request.
    New(u64),
    /// Request `id` is still unanswered.
    AlreadyPending(u64),
}

/// A quit the renderer has yet to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingQuit {
    id: u64,
    /// The renderer said it received the request, so it is saving.
    acknowledged: bool,
}

#[derive(Default)]
struct ShutdownState {
    ready: bool,
    approved: bool,
    next_id: u64,
    pending: Option<PendingQuit>,
}

impl ShutdownState {
    fn request(&mut self) -> DeferRequest {
        if !self.ready || self.approved {
            return DeferRequest::Proceed;
        }
        if let Some(pending) = self.pending {
            return DeferRequest::AlreadyPending(pending.id);
        }
        self.next_id += 1;
        self.pending = Some(PendingQuit {
            id: self.next_id,
            acknowledged: false,
        });
        DeferRequest::New(self.next_id)
    }

    fn acknowledge(&mut self, id: u64) {
        if let Some(pending) = self.pending.as_mut().filter(|pending| pending.id == id) {
            pending.acknowledged = true;
        }
    }

    fn respond(&mut self, id: u64, saved: bool) -> Option<bool> {
        self.pending.take_if(|pending| pending.id == id)?;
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

    /// Forgets request `id`, which never reached the renderer.
    fn withdraw(&mut self, id: u64) {
        self.pending.take_if(|pending| pending.id == id);
    }

    /// Ends request `id` if the renderer has not acknowledged it. Returns
    /// `true` if so; a request that was acknowledged, answered or superseded
    /// is left alone.
    fn expire_unacknowledged(&mut self, id: u64) -> bool {
        let expired = self
            .pending
            .take_if(|pending| pending.id == id && !pending.acknowledged)
            .is_some();
        if expired {
            self.ready = false;
        }
        expired
    }
}

type State = Mutex<ShutdownState>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Acknowledgement {
    request_id: u64,
}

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
    app.listen("lattice:shutdown-acknowledged", move |event| {
        if let Ok(received) = serde_json::from_str::<Acknowledgement>(event.payload()) {
            handle
                .state::<State>()
                .lock()
                .acknowledge(received.request_id);
        }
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
            keep_open(&handle);
        }
    });
    #[cfg(target_os = "macos")]
    macos::install(app)?;
    Ok(())
}

/// Answers a quit AppKit is waiting on with "not now", so it can be asked again.
fn keep_open(_app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    macos::reply(_app, false);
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

/// What sending a quit request to the renderer came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deferral {
    /// Nothing holds the quit.
    Proceed,
    /// The renderer was sent a new request, which it has to acknowledge.
    Asked(u64),
    /// An earlier request is still unanswered.
    Waiting,
    /// The request could not be sent. The app stays open: the renderer may
    /// hold unsaved work, and the next quit asks again.
    Undelivered,
}

fn ask_renderer(
    state: &State,
    window_present: bool,
    emit: impl FnOnce(u64) -> Result<(), String>,
) -> Deferral {
    if !window_present {
        state.lock().mark_unready();
        return Deferral::Proceed;
    }
    // Bound first, so the lock is not held while the event is sent.
    let request = state.lock().request();
    let (id, new) = match request {
        DeferRequest::Proceed => return Deferral::Proceed,
        DeferRequest::New(id) => (id, true),
        DeferRequest::AlreadyPending(id) => (id, false),
    };
    match emit(id) {
        Ok(()) if new => Deferral::Asked(id),
        Ok(()) => Deferral::Waiting,
        Err(error) => {
            tracing::error!(
                request_id = id,
                %error,
                "Could not ask the renderer to save; keeping the app open"
            );
            if new {
                state.lock().withdraw(id);
                Deferral::Undelivered
            } else {
                Deferral::Waiting
            }
        }
    }
}

fn exit_unless_acknowledged(app: tauri::AppHandle, id: u64) {
    // raw-spawn: bounded renderer quit-acknowledgment deadline; must fire even if the renderer hangs during quit
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(ACKNOWLEDGE_TIMEOUT).await;
        let Some(state) = app.try_state::<State>() else {
            return;
        };
        if !state.lock().expire_unacknowledged(id) {
            return;
        }
        tracing::warn!(
            request_id = id,
            timeout_secs = ACKNOWLEDGE_TIMEOUT.as_secs(),
            "Renderer did not acknowledge the quit request; it is hung, so the quit proceeds"
        );
        // Re-enters ExitRequested -> defer() returns false (not ready) ->
        // graceful_shutdown -> finish_native_termination (replies YES to AppKit).
        app.exit(0);
    });
}

/// Returns true when native destruction must be prevented.
///
/// If the `"main"` webview window is already gone, readiness is cleared and
/// shutdown proceeds, so the process cannot wedge headless. While it is there,
/// only the renderer's answer lets the app close, with one exception: a
/// renderer that does not even acknowledge the request in
/// [`ACKNOWLEDGE_TIMEOUT`] is hung and can save nothing.
pub fn defer(app: &tauri::AppHandle) -> bool {
    let Some(state) = app.try_state::<State>() else {
        return false;
    };
    let window_present = app.get_webview_window("main").is_some();
    let deferral = ask_renderer(&state, window_present, |id| {
        app.emit_to("main", "lattice:shutdown-requested", id)
            .map_err(|error| error.to_string())
    });
    match deferral {
        Deferral::Proceed => return false,
        Deferral::Asked(id) => exit_unless_acknowledged(app.clone(), id),
        Deferral::Waiting => {}
        Deferral::Undelivered => keep_open(app),
    }
    true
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

    fn ready() -> State {
        State::new(ShutdownState {
            ready: true,
            ..Default::default()
        })
    }

    #[test]
    fn a_request_that_cannot_be_sent_keeps_the_app_open_and_is_asked_again() {
        let state = ready();
        assert_eq!(
            ask_renderer(&state, true, |_| Err("webview ipc channel closed".into())),
            Deferral::Undelivered
        );
        assert!(state.lock().ready, "the renderer may hold unsaved work");
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(2));
    }

    #[test]
    fn a_repeat_that_cannot_be_sent_leaves_the_first_request_standing() {
        let state = ready();
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(1));
        assert_eq!(
            ask_renderer(&state, true, |_| Err("webview ipc channel closed".into())),
            Deferral::Waiting
        );
        assert_eq!(state.lock().respond(1, true), Some(true));
    }

    #[test]
    fn a_quit_proceeds_when_the_window_is_gone() {
        let state = ready();
        assert_eq!(
            ask_renderer(&state, false, |_| panic!("no window to ask")),
            Deferral::Proceed
        );
        assert!(!state.lock().ready);
    }

    #[test]
    fn a_save_that_outlasts_the_deadline_is_waited_for() {
        let state = ready();
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(1));
        state.lock().acknowledge(1);
        assert!(!state.lock().expire_unacknowledged(1));
        assert_eq!(
            ask_renderer(&state, true, |_| Ok(())),
            Deferral::Waiting,
            "a repeated quit still waits for the save"
        );
        assert_eq!(state.lock().respond(1, true), Some(true));
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Proceed);
    }

    #[test]
    fn a_renderer_that_never_acknowledges_does_not_hold_the_quit() {
        let state = ready();
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(1));
        state.lock().acknowledge(99);
        assert!(!state.lock().expire_unacknowledged(99));
        assert!(state.lock().expire_unacknowledged(1));
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Proceed);
    }

    #[test]
    fn the_deadline_of_an_answered_request_does_not_touch_a_later_one() {
        let state = ready();
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(1));
        assert_eq!(state.lock().respond(1, false), Some(false));
        assert_eq!(ask_renderer(&state, true, |_| Ok(())), Deferral::Asked(2));
        assert!(!state.lock().expire_unacknowledged(1));
        assert!(state.lock().ready);
        assert_eq!(state.lock().respond(2, true), Some(true));
    }
}
