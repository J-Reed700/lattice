//! Every event the vault sends to the window.
use std::path::Path;

use super::watcher::AppHandleCell;

fn emit(app_handle: &AppHandleCell, name: &str, payload: serde_json::Value) {
    use tauri::Emitter;
    let guard = match app_handle.read() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    let Some(handle) = guard.as_ref() else {
        return;
    };
    if let Err(error) = handle.emit(name, payload) {
        tracing::warn!(%error, event = name, "failed to emit a vault event");
    }
}

pub(crate) fn emit_note_imported(app_handle: &AppHandleCell, note_id: &str) {
    emit(
        app_handle,
        "vault:note-imported",
        serde_json::json!({ "noteId": note_id }),
    );
}

/// SQL saved the note but its file could not be written.
pub(crate) fn emit_write_error(
    app_handle: &AppHandleCell,
    note_id: Option<&str>,
    target: &Path,
    error: &str,
) {
    emit(
        app_handle,
        "vault:write-error",
        serde_json::json!({
            "noteId": note_id,
            "target": target.display().to_string(),
            "error": error,
        }),
    );
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultWatcherErrorEvent {
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VaultRescanBlockedEvent {
    pub reason: String,
    pub candidates: usize,
    pub total_rows: usize,
}

pub(crate) fn emit_watcher_error(app_handle: &AppHandleCell, error: &str) {
    let payload = VaultWatcherErrorEvent {
        error: error.to_string(),
    };
    match serde_json::to_value(payload) {
        Ok(value) => emit(app_handle, "vault:watcher-error", value),
        Err(err) => tracing::warn!(%err, "failed to serialize vault:watcher-error event"),
    }
}

/// Tell the frontend a rescan declined to delete, so the user finds out from
/// the UI rather than from noticing missing notes later.
pub(crate) fn emit_rescan_blocked(
    app_handle: &AppHandleCell,
    reason: &str,
    candidates: usize,
    total_rows: usize,
) {
    let payload = VaultRescanBlockedEvent {
        reason: reason.to_string(),
        candidates,
        total_rows,
    };
    match serde_json::to_value(payload) {
        Ok(value) => emit(app_handle, "vault:rescan-blocked", value),
        Err(err) => tracing::warn!(%err, "failed to serialize vault:rescan-blocked event"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VaultConflictDto {
    #[serde(rename_all = "camelCase")]
    KeptCopy {
        id: String,
        note_id: String,
        note_title: String,
        copy_id: String,
        copy_title: String,
    },
    #[serde(rename_all = "camelCase")]
    SetAside {
        id: String,
        note_id: String,
        note_title: String,
        set_aside_path: String,
    },
}

pub(crate) fn emit_note_conflict(app_handle: &AppHandleCell, conflict: &VaultConflictDto) {
    match serde_json::to_value(conflict) {
        Ok(payload) => emit(app_handle, "vault:note-conflict", payload),
        Err(error) => tracing::warn!(%error, "failed to serialize vault:note-conflict event"),
    }
}
