//! Settings Plugin - Settings management commands
//!
//! Thin plugin wrapper for settings CRUD operations via use cases.

use crate::features::settings::text_files::{self, FileFilterDto, NativeDialogs};
use crate::interfaces::di::Container;
use lattice_core::application::contracts::settings::{
    ExportSettingsRequestDto, ImportSettingsRequestDto, SettingsCategory, SettingsDto,
    UpdateSettingsRequestDto,
};
use lattice_core::application::ports::llm_port::{InvalidationCause, RemoteHeader, RemoteServer};
use lattice_core::application::services::credentials::remote_auth::{self, StoredAuthScheme};
use lattice_core::domain::models::model_ref::CloudProvider;
use lattice_core::shared::error::AppError;
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::http::{auth_header_map, reqwest_client_builder};
use lattice_core::shared::ipc::ApiError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use tauri::{
    plugin::{Builder, TauriPlugin},
    AppHandle, Runtime, State, Theme,
};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    pub category: Option<String>,
    pub updates: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportSettingsRequest {
    pub settings: String,
    pub merge: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TestOllamaConnectionRequest {
    pub ollama_url: String,
    #[serde(default)]
    pub auth_header_name: String,
    #[serde(default)]
    pub auth_header_value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TestOllamaConnectionResponse {
    pub endpoint: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TestCustomToolRequest {
    pub endpoint: String,
    pub query_param: String,
    pub max_results_param: Option<String>,
    pub default_max_results: u32,
    pub query: String,
    pub max_results: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TestCustomToolResponse {
    pub final_url: String,
    pub status: u16,
    pub content_type: Option<String>,
    pub body_preview: String,
}

fn parse_category(category: &str) -> Result<SettingsCategory, AppError> {
    SettingsCategory::from_str(category).map_err(AppError::InvalidInput)
}

fn validate_and_normalize_ollama_url(raw_url: &str) -> Result<String, AppError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Ollama URL is required".to_string()));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|e| AppError::InvalidInput(format!("Invalid Ollama URL: {}", e)))?;

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::InvalidInput(
            "Ollama URL must use http or https".to_string(),
        ));
    }

    if parsed.host_str().is_none() {
        return Err(AppError::InvalidInput(
            "Ollama URL must include a host".to_string(),
        ));
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::InvalidInput(
            "Credentials in URL are not allowed. Use auth header fields instead.".to_string(),
        ));
    }

    Ok(trimmed.trim_end_matches('/').to_string())
}

fn build_http_client(header: Option<&RemoteHeader>) -> Result<Client, AppError> {
    // Do not follow HTTP redirects on clients carrying custom auth headers:
    // cross-origin redirects could leak credentials or downgrade POST to GET.
    let mut builder = reqwest_client_builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(header) = header {
        builder = builder.default_headers(auth_header_map(&header.name, &header.value)?);
    }

    builder
        .build()
        .map_err(|e| AppError::Network(format!("Failed to build HTTP client: {}", WithCauses(&e))))
}

async fn fetch_models_from_tags(client: &Client, base_url: &str) -> Result<Vec<String>, AppError> {
    let endpoint = format!("{}/api/tags", base_url);
    let response = client.get(&endpoint).send().await.map_err(|e| {
        AppError::Network(format!("Failed to reach {}: {}", endpoint, WithCauses(&e)))
    })?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(AppError::Network(format!(
            "{} returned {}: {}",
            endpoint, status, body
        )));
    }

    let body: serde_json::Value = response.json().await.map_err(|e| {
        AppError::Deserialization(format!(
            "Invalid response from {}: {}",
            endpoint,
            WithCauses(&e)
        ))
    })?;

    let mut models = Vec::new();
    if let Some(items) = body.get("models").and_then(|data| data.as_array()) {
        for item in items {
            if let Some(name) = item.get("name").and_then(|id| id.as_str()) {
                let model_name = name.trim();
                if !model_name.is_empty() && !models.iter().any(|m| m == model_name) {
                    models.push(model_name.to_string());
                }
            }
        }
    }

    if models.is_empty() {
        return Err(AppError::Deserialization(format!(
            "{} did not include any model names",
            endpoint
        )));
    }

    Ok(models)
}

/// Try an Ollama connection. A blank header value tries the one already
/// stored for the saved server URL.
#[tauri::command]
#[specta::specta]
pub async fn test_ollama_connection(
    container: State<'_, Container>,
    request: TestOllamaConnectionRequest,
) -> Result<TestOllamaConnectionResponse, ApiError> {
    let saved = container.get_settings_use_case().execute().await?;
    let header = remote_auth::header_for_test(
        container.credentials().as_ref(),
        RemoteServer::Ollama,
        &request.ollama_url,
        &request.auth_header_name,
        &request.auth_header_value,
        &saved.llm.ollama_url,
    )
    .await?;
    probe_ollama_connection(&request.ollama_url, header).await
}

pub(crate) async fn probe_ollama_connection(
    ollama_url: &str,
    header: Option<RemoteHeader>,
) -> Result<TestOllamaConnectionResponse, ApiError> {
    let base_url = validate_and_normalize_ollama_url(ollama_url).map_err(ApiError::from)?;
    let client = build_http_client(header.as_ref()).map_err(ApiError::from)?;

    let models = fetch_models_from_tags(&client, &base_url)
        .await
        .map_err(|err| {
            ApiError::from(AppError::Network(format!(
                "Could not list Ollama models from /api/tags ({err}). Check the URL and authentication. For a llama.cpp or OpenAI-compatible server, select the OpenAI-compatible format."
            )))
        })?;
    Ok(TestOllamaConnectionResponse {
        endpoint: "/api/tags".into(),
        models,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn test_custom_tool(
    request: TestCustomToolRequest,
) -> Result<TestCustomToolResponse, ApiError> {
    let endpoint = request.endpoint.trim();
    if endpoint.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "Endpoint is required".to_string(),
        )));
    }

    let query_param = request.query_param.trim();
    if query_param.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "queryParam is required".to_string(),
        )));
    }

    let mut url = Url::parse(endpoint).map_err(|error| {
        ApiError::from(AppError::InvalidInput(format!(
            "Invalid endpoint URL '{}': {}",
            endpoint, error
        )))
    })?;
    match url.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(ApiError::from(AppError::InvalidInput(format!(
                "Unsupported URL scheme '{}'. Use http or https.",
                scheme
            ))));
        }
    }

    let query = request.query.trim();
    if query.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "Test query is required".to_string(),
        )));
    }

    let requested_max = request.max_results.unwrap_or(request.default_max_results);
    let clamped_max = requested_max.max(1);

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair(query_param, query);
        if let Some(max_param) = request
            .max_results_param
            .as_ref()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
        {
            pairs.append_pair(max_param, &clamped_max.to_string());
        }
    }

    // Match runtime `custom_tool_client`: disable redirects so probes cannot
    // follow cross-origin redirects or pass Test only to fail at runtime.
    let client = reqwest_client_builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| {
            let sanitized = error.without_url();
            ApiError::from(AppError::Network(format!(
                "Failed to build HTTP client: {}",
                WithCauses(&sanitized)
            )))
        })?;

    let mut response = client.get(url.clone()).send().await.map_err(|error| {
        let sanitized = error.without_url();
        ApiError::from(AppError::Network(format!(
            "Failed to call custom tool endpoint: {}",
            WithCauses(&sanitized)
        )))
    })?;

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_string());
    // Physical OOM guard: `test_custom_tool` only displays a 2,000-character
    // preview, so cap streamed bytes at 64 KiB instead of buffering an
    // arbitrarily large HTTP response body into memory.
    const MAX_PREVIEW_READ_BYTES: usize = 64 * 1024;
    let mut raw_body = Vec::new();
    let mut truncated_bytes = false;
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = MAX_PREVIEW_READ_BYTES.saturating_sub(raw_body.len());
        if chunk.len() > remaining {
            if let Some(prefix) = chunk.get(..remaining) {
                raw_body.extend_from_slice(prefix);
            }
            truncated_bytes = true;
            break;
        }
        raw_body.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&raw_body);
    let mut body_preview = body.chars().take(2000).collect::<String>();
    if truncated_bytes || body.chars().count() > 2000 {
        body_preview.push('…');
    }

    if !status.is_success() {
        return Err(ApiError::from(AppError::Network(format!(
            "Custom tool endpoint returned {}. {}",
            status, body_preview
        ))));
    }

    let mut sanitized_url = url;
    let _ = sanitized_url.set_username("");
    let _ = sanitized_url.set_password(None);

    Ok(TestCustomToolResponse {
        final_url: sanitized_url.to_string(),
        status: status.as_u16(),
        content_type,
        body_preview,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_settings(container: State<'_, Container>) -> Result<SettingsDto, ApiError> {
    let settings = container
        .get_settings_use_case()
        .execute()
        .await
        .map_err(ApiError::from)?;

    Ok(settings)
}

/// The scheme of each remote server's stored authentication header value,
/// or `None` where nothing is stored. The values themselves never leave the
/// keyring.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuthStatusDto {
    pub ollama: Option<StoredAuthScheme>,
    pub llama_cpp: Option<StoredAuthScheme>,
}

#[tauri::command]
#[specta::specta]
pub async fn get_remote_auth_header_status(
    container: State<'_, Container>,
) -> Result<RemoteAuthStatusDto, ApiError> {
    let credentials = container.credentials();
    Ok(RemoteAuthStatusDto {
        ollama: remote_auth::stored_scheme(credentials.as_ref(), RemoteServer::Ollama).await?,
        llama_cpp: remote_auth::stored_scheme(credentials.as_ref(), RemoteServer::LlamaCpp).await?,
    })
}

/// Save (`Some`) or clear (`None`, or blank) the authentication header value
/// of a remote model server. The value goes to the keyring and is never
/// returned.
#[tauri::command]
#[specta::specta]
pub async fn save_remote_auth_header_value(
    container: State<'_, Container>,
    server: RemoteServer,
    value: Option<String>,
) -> Result<(), ApiError> {
    container
        .settings_repository()
        .store_header_value(server, value.as_deref())
        .await?;
    container.invalidate_llm_instances(InvalidationCause::RemoteAuthChanged { server });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_settings_category(
    category: String,
    container: State<'_, Container>,
) -> Result<HashMap<String, serde_json::Value>, ApiError> {
    let category = parse_category(&category).map_err(ApiError::from)?;
    let value = container
        .get_settings_use_case()
        .get_category(category)
        .await
        .map_err(ApiError::from)?;
    match value {
        serde_json::Value::Object(fields) => Ok(fields.into_iter().collect()),
        _ => Err(ApiError::from(AppError::InvalidData(
            "Settings category must serialize to an object".into(),
        ))),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    settings: UpdateSettingsRequest,
    container: State<'_, Container>,
) -> Result<SettingsDto, ApiError> {
    let category = match settings.category {
        Some(category) => Some(parse_category(&category).map_err(ApiError::from)?),
        None => None,
    };

    // Cache invalidation lives in the use case (`SettingsSideEffectsPort`), so
    // internal callers get the same invalidation as this command.
    let updated = container
        .update_settings_use_case()
        .execute(UpdateSettingsRequestDto {
            category,
            updates: settings.updates,
        })
        .await
        .map_err(ApiError::from)?;

    Ok(updated)
}

#[tauri::command]
#[specta::specta]
pub async fn reset_settings(container: State<'_, Container>) -> Result<SettingsDto, ApiError> {
    let reset = container
        .reset_settings_use_case()
        .reset_all()
        .await
        .map_err(ApiError::from)?;

    Ok(reset)
}

#[tauri::command]
#[specta::specta]
pub async fn export_settings(container: State<'_, Container>) -> Result<String, ApiError> {
    let temp_file = tempfile::Builder::new()
        .prefix("lattice-settings-export-")
        .suffix(".json")
        .tempfile()
        .map_err(|e| {
            ApiError::from(AppError::Io {
                message: format!("Failed to create temporary export file: {}", e),
                kind: e.kind().to_string(),
            })
        })?;
    let export_path = temp_file.path().to_path_buf();
    let request = ExportSettingsRequestDto {
        path: export_path.to_string_lossy().to_string(),
    };

    container
        .export_settings_use_case()
        .execute(request)
        .await
        .map_err(ApiError::from)?;

    let settings_json = tokio::fs::read_to_string(&export_path).await.map_err(|e| {
        ApiError::from(AppError::Io {
            message: format!("Failed to read exported settings: {}", e),
            kind: e.kind().to_string(),
        })
    })?;

    Ok(settings_json)
}

#[tauri::command]
#[specta::specta]
pub async fn import_settings(
    request: ImportSettingsRequest,
    container: State<'_, Container>,
) -> Result<SettingsDto, ApiError> {
    let temp_file = tempfile::Builder::new()
        .prefix("lattice-settings-import-")
        .suffix(".json")
        .tempfile()
        .map_err(|e| {
            ApiError::from(AppError::Io {
                message: format!("Failed to create temporary import file: {}", e),
                kind: e.kind().to_string(),
            })
        })?;
    let import_path = temp_file.path().to_path_buf();
    tokio::fs::write(&import_path, request.settings)
        .await
        .map_err(|e| {
            ApiError::from(AppError::Io {
                message: format!("Failed to write import settings: {}", e),
                kind: e.kind().to_string(),
            })
        })?;

    let import_request = ImportSettingsRequestDto {
        path: import_path.to_string_lossy().to_string(),
        merge: request.merge.unwrap_or(false),
    };

    let imported = container
        .import_settings_use_case()
        .execute(import_request)
        .await
        .map_err(ApiError::from)?;

    Ok(imported.settings)
}

/// Shows the platform's save dialog, offering `suggested_name`, and writes
/// `contents` to the file the user picks. `false` when the user cancels.
#[tauri::command]
#[specta::specta]
pub async fn save_text_file<R: Runtime>(
    app: AppHandle<R>,
    suggested_name: String,
    filters: Vec<FileFilterDto>,
    contents: String,
) -> Result<bool, ApiError> {
    text_files::save(
        &NativeDialogs::new(app),
        &suggested_name,
        &filters,
        &contents,
    )
    .await
    .map_err(ApiError::from)
}

/// Shows the platform's open dialog and returns the text of the file the user
/// picks. `None` when the user cancels.
#[tauri::command]
#[specta::specta]
pub async fn open_text_file<R: Runtime>(
    app: AppHandle<R>,
    filters: Vec<FileFilterDto>,
) -> Result<Option<String>, ApiError> {
    text_files::open(&NativeDialogs::new(app), &filters)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_system_theme<R: Runtime>(window: tauri::Window<R>) -> Result<String, ApiError> {
    let theme_value = match window.theme() {
        Ok(Theme::Dark) => "dark",
        Ok(Theme::Light) => "light",
        _ => "system",
    };

    Ok(theme_value.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn validate_folder_path(
    path: String,
    container: State<'_, Container>,
) -> Result<bool, ApiError> {
    let use_case = container.validate_settings_use_case();
    Ok(use_case.validate_folder_path(&path))
}

/// Adds a folder to the indexed-paths watch list.
///
/// Thin wrapper around `UpdateSettingsUseCase` — read current
/// indexed_paths, append, replay through update. The use case enforces
/// CWE-22 path validation on the resulting array, so a malicious
/// frontend cannot bypass via a raw `update_settings` call either.
///
/// Idempotent: adding a path that's already present is a no-op (no
/// duplicate entry).
#[tauri::command]
#[specta::specta]
pub async fn add_watch_folder(
    path: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "watch folder path cannot be empty".to_string(),
        )));
    }

    // Read current indexed_paths from the SSOT.
    let current = container
        .get_settings_use_case()
        .execute()
        .await
        .map_err(ApiError::from)?;

    if current.indexing.indexed_paths.contains(&trimmed) {
        // Already present — idempotent no-op.
        return Ok(());
    }

    let mut next_paths = current.indexing.indexed_paths.clone();
    next_paths.push(trimmed);

    let mut updates = HashMap::new();
    updates.insert(
        "indexedPaths".to_string(),
        serde_json::to_value(next_paths).map_err(|e| {
            ApiError::from(AppError::Serialization(format!(
                "Failed to serialize indexedPaths: {e}"
            )))
        })?,
    );

    container
        .update_settings_use_case()
        .update_category(SettingsCategory::Indexing, updates)
        .await
        .map_err(ApiError::from)?;

    Ok(())
}

/// Removes a folder from the indexed-paths watch list.
///
/// Thin wrapper around `UpdateSettingsUseCase`. Idempotent: removing a
/// path that isn't in the list is a no-op (no error).
#[tauri::command]
#[specta::specta]
pub async fn remove_watch_folder(
    path: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "watch folder path cannot be empty".to_string(),
        )));
    }

    let current = container
        .get_settings_use_case()
        .execute()
        .await
        .map_err(ApiError::from)?;

    if !current.indexing.indexed_paths.contains(&trimmed) {
        // Not present — idempotent no-op.
        return Ok(());
    }

    let next_paths: Vec<String> = current
        .indexing
        .indexed_paths
        .iter()
        .filter(|p| **p != trimmed)
        .cloned()
        .collect();

    let mut updates = HashMap::new();
    updates.insert(
        "indexedPaths".to_string(),
        serde_json::to_value(next_paths).map_err(|e| {
            ApiError::from(AppError::Serialization(format!(
                "Failed to serialize indexedPaths: {e}"
            )))
        })?,
    );

    container
        .update_settings_use_case()
        .update_category(SettingsCategory::Indexing, updates)
        .await
        .map_err(ApiError::from)?;

    Ok(())
}

/// Save a cloud credential through the same OS keyring as other app credentials.
#[tauri::command]
#[specta::specta]
pub async fn set_cloud_api_key(
    container: State<'_, Container>,
    provider: String,
    key: String,
) -> Result<(), ApiError> {
    let cloud = match provider.as_str() {
        "openai" => Some(CloudProvider::Openai),
        "anthropic" => Some(CloudProvider::Anthropic),
        "google" => Some(CloudProvider::Google),
        _ => None,
    };
    let Some(cloud) = cloud.filter(|_| !key.trim().is_empty()) else {
        return Err(ApiError::from(AppError::InvalidInput(
            "Choose a cloud provider and enter its API key".into(),
        )));
    };
    container
        .set_api_key_use_case()
        .execute(provider, key)
        .await
        .map_err(ApiError::from)?;
    container.invalidate_llm_instances(InvalidationCause::CredentialsChanged { provider: cloud });
    Ok(())
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("settings")
        .invoke_handler(tauri::generate_handler![
            crate::interfaces::commands::cloud_models::list_cloud_models,
            crate::interfaces::commands::cloud_models::get_model_limits,
            set_cloud_api_key,
            get_settings,
            get_settings_category,
            update_settings,
            reset_settings,
            export_settings,
            import_settings,
            save_text_file,
            open_text_file,
            get_system_theme,
            validate_folder_path,
            test_ollama_connection,
            save_remote_auth_header_value,
            get_remote_auth_header_status,
            crate::interfaces::commands::model_setup::test_llama_cpp_connection,
            test_custom_tool,
            add_watch_folder,
            remove_watch_folder,
        ])
        .build()
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
