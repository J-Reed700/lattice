//! Health plugin commands - system health and diagnostics

use crate::features::health::backend_logs;
use crate::features::health::commands as health_commands;
use crate::interfaces::di::Container;
use lattice_core::shared::ipc::{ApiError, ErrorCode};
use tauri::State;

pub use super::types::*;

#[tauri::command]
#[specta::specta]
pub async fn health_check(container: State<'_, Container>) -> Result<HealthStatus, ApiError> {
    let response = health_commands::health_check_impl(container.inner())
        .await
        .map_err(|e| ApiError {
            code: ErrorCode::InternalError,
            message: e,
            details: None,
        })?;

    Ok(HealthStatus {
        status: response.status,
        database: response.database,
        embedding_model: response.embedding_model,
        llm: response.llm,
        timestamp: response.timestamp,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_system_stats(container: State<'_, Container>) -> Result<SystemStats, ApiError> {
    let stats = health_commands::get_system_stats_impl(container.inner())
        .await
        .map_err(|e| ApiError {
            code: ErrorCode::InternalError,
            message: e,
            details: None,
        })?;

    Ok(SystemStats {
        total_documents: stats.total_documents,
        total_chunks: stats.total_chunks,
        total_tags: stats.total_tags,
        storage_size_bytes: stats.storage_size_bytes,
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_version() -> Result<String, ApiError> {
    Ok(health_commands::get_version())
}

#[tauri::command]
#[specta::specta]
pub async fn initialize_database(container: State<'_, Container>) -> Result<String, ApiError> {
    let response = container
        .initialize_database_use_case()
        .execute()
        .await
        .map_err(ApiError::from)?;

    let schema_version = response.schema_version.unwrap_or(0);
    let message = if response.is_new_database {
        format!("Database initialized (schema v{})", schema_version)
    } else {
        format!("Database ready (schema v{})", schema_version)
    };

    Ok(message)
}

/// The newest lines of the backend's log file, oldest first. No `limit`
/// returns every line the log files hold; no log file yet gives an empty list.
#[tauri::command]
#[specta::specta]
pub async fn get_backend_logs(limit: Option<u32>) -> Result<Vec<BackendLogEntry>, ApiError> {
    tokio::task::spawn_blocking(move || backend_logs::recent_backend_logs(limit))
        .await
        .map_err(|e| ApiError {
            code: ErrorCode::InternalError,
            message: format!("Failed to read backend logs: {}", e),
            details: None,
        })?
        .map_err(ApiError::from)
}

/// Inspect hardware capabilities, bundled `llama-server` sidecar status, active
/// chat/embedding server connectivity, and vector index readiness.
#[tauri::command]
#[specta::specta]
pub async fn get_local_ai_diagnostics(
    container: State<'_, Container>,
) -> Result<LocalAiDiagnostics, ApiError> {
    Ok(container.collect_local_ai_diagnostics(false).await)
}

/// Self-healing zero-restart recovery: clears cached runtime/preflight/device
/// state, reloads active embedding and chat models, hot-rebinds the vector
/// index, and returns a fresh Local AI Diagnostics report.
#[tauri::command]
#[specta::specta]
pub async fn reconnect_local_ai(
    container: State<'_, Container>,
) -> Result<LocalAiDiagnostics, ApiError> {
    Ok(container.reconnect_local_ai().await)
}
