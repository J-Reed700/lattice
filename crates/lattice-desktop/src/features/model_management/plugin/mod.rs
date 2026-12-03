//! Model management plugin.
//!
//! Registers model download/management and catalog/discovery commands.

pub mod commands;

use lattice_core::application::ports::download_manager::DownloadEvent;
use serde::Serialize;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

#[derive(Clone, Serialize)]
#[serde(tag = "type")]
pub enum DownloadEventDto {
    #[serde(rename = "started")]
    Started { id: String },
    #[serde(rename = "progress")]
    Progress {
        id: String,
        bytes_downloaded: u64,
        bytes_per_second: f64,
    },
    #[serde(rename = "paused")]
    Paused { id: String },
    #[serde(rename = "resumed")]
    Resumed { id: String },
    #[serde(rename = "completed")]
    Completed { id: String },
    #[serde(rename = "failed")]
    Failed { id: String, error: String },
    #[serde(rename = "cancelled")]
    Cancelled { id: String },
}

impl From<DownloadEvent> for DownloadEventDto {
    fn from(event: DownloadEvent) -> Self {
        match event {
            DownloadEvent::Started { id } => Self::Started { id },
            DownloadEvent::Progress {
                id,
                bytes_downloaded,
                bytes_per_second,
            } => Self::Progress {
                id,
                bytes_downloaded,
                bytes_per_second,
            },
            DownloadEvent::Paused { id } => Self::Paused { id },
            DownloadEvent::Resumed { id } => Self::Resumed { id },
            DownloadEvent::Completed { id } => Self::Completed { id },
            DownloadEvent::Failed { id, error } => Self::Failed { id, error },
            DownloadEvent::Cancelled { id } => Self::Cancelled { id },
        }
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("model")
        .invoke_handler(tauri::generate_handler![
            // Download/management commands
            commands::download_model,
            commands::check_first_run_status,
            commands::download_default_embedding_model,
            commands::list_leftover_embedding_files,
            commands::remove_leftover_embedding_files,
            commands::delete_model,
            commands::list_downloaded_models,
            commands::is_model_already_downloaded,
            commands::set_active_embedding_model,
            commands::set_active_chat_model,
            commands::get_active_chat_model,
            commands::get_active_embedding_model,
            commands::get_active_models,
            commands::clear_active_chat_model,
            commands::clear_active_embedding_model,
            commands::set_active_utility_model,
            commands::clear_active_utility_model,
            commands::warm_up_active_chat_model,
            commands::warm_up_active_utility_model,
            commands::warm_up_learning_model,
            commands::unload_local_model,
            commands::list_loaded_models,
            commands::warmup_status,
            commands::last_learning_window_shortfall,
            // Catalog/discovery commands
            crate::features::model_management::commands::detect_system_capabilities,
            crate::features::model_management::commands::recommend_chat_models,
            crate::features::model_management::commands::read_model_fits,
            crate::features::model_management::commands::get_compatible_models,
            crate::features::model_management::commands::get_all_recommended_models,
            crate::features::model_management::commands::search_model_catalog,
            crate::features::model_management::commands::get_model_variants,
            crate::features::model_management::commands::refresh_model_catalog,
            crate::features::model_management::commands::clear_model_catalog_cache,
            crate::features::model_management::commands::get_model_catalog_stats,
            commands::get_model_download_path,
        ])
        .build()
}
