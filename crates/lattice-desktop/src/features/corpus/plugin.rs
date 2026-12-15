//! The orthogonal `"corpus"` Tauri plugin.
//!
//! Six thin IPC commands delegating directly to `CompositeCorpusService` on
//! `Container`. Zero `sqlx` imports and zero cross-feature imports.

use crate::interfaces::di::Container;
use lattice_core::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryPageDto, CorpusListRequestDto, CorpusSearchPageDto,
    CorpusSearchRequestDto, CorpusSourceListDto,
};
use lattice_core::domain::corpus::CorpusSourceId;
use lattice_core::shared::ipc::ApiError;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime, State,
};

/// Binary Tauri IPC response (raw bytes without JSON number-array encoding),
/// typed as `ArrayBuffer` in generated TypeScript bindings.
pub struct BinaryIpcResponse(tauri::ipc::Response);

impl BinaryIpcResponse {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(tauri::ipc::Response::new(bytes))
    }
}

impl tauri::ipc::IpcResponse for BinaryIpcResponse {
    fn body(self) -> tauri::Result<tauri::ipc::InvokeResponseBody> {
        self.0.body()
    }
}

impl specta::Type for BinaryIpcResponse {
    fn inline(_type_map: &mut specta::TypeMap, _generics: specta::Generics) -> specta::DataType {
        specta::datatype::GenericType::from(std::borrow::Cow::Borrowed("ArrayBuffer")).into()
    }
}

/// List all corpus sources across registered providers.
#[tauri::command]
#[specta::specta]
pub async fn corpus_list_sources(
    container: State<'_, Container>,
) -> Result<CorpusSourceListDto, ApiError> {
    container
        .corpus()
        .list_sources()
        .await
        .map_err(ApiError::from)
}

/// List entries (flat or directory mode, keyset-paginated) within a corpus source.
#[tauri::command]
#[specta::specta]
pub async fn corpus_list_entries(
    request: CorpusListRequestDto,
    container: State<'_, Container>,
) -> Result<CorpusEntryPageDto, ApiError> {
    container
        .corpus()
        .list_entries(&request)
        .await
        .map_err(ApiError::from)
}

/// Read text/metadata content for an entry inside a corpus source.
#[tauri::command]
#[specta::specta]
pub async fn corpus_read_entry(
    source_id: CorpusSourceId,
    path: String,
    container: State<'_, Container>,
) -> Result<CorpusEntryContentDto, ApiError> {
    container
        .corpus()
        .read_entry(&source_id, &path)
        .await
        .map_err(ApiError::from)
}

/// Read raw binary bytes for an entry inside a corpus source over binary IPC.
#[tauri::command]
#[specta::specta]
pub async fn corpus_read_entry_bytes(
    source_id: CorpusSourceId,
    path: String,
    container: State<'_, Container>,
) -> Result<BinaryIpcResponse, ApiError> {
    let bytes = container
        .corpus()
        .read_entry_bytes(&source_id, &path)
        .await
        .map_err(ApiError::from)?;
    Ok(BinaryIpcResponse::new(bytes))
}

/// Search passages and paths inside a single corpus source.
#[tauri::command]
#[specta::specta]
pub async fn corpus_search_source(
    request: CorpusSearchRequestDto,
    container: State<'_, Container>,
) -> Result<CorpusSearchPageDto, ApiError> {
    container
        .corpus()
        .search(&request)
        .await
        .map_err(ApiError::from)
}

/// Reveal an entry in the host operating system's file manager.
#[tauri::command]
#[specta::specta]
pub async fn corpus_reveal_entry(
    source_id: CorpusSourceId,
    path: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    container
        .corpus()
        .reveal_entry(&source_id, &path)
        .await
        .map_err(ApiError::from)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("corpus")
        .invoke_handler(tauri::generate_handler![
            corpus_list_sources,
            corpus_list_entries,
            corpus_read_entry,
            corpus_read_entry_bytes,
            corpus_search_source,
            corpus_reveal_entry,
        ])
        .build()
}
