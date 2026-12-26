//! The `explorer` Tauri plugin. Filesystem work runs on the blocking pool:
//! a search may take its full two seconds and must not stall the runtime.

use super::index::dto::FolderIndexStatusDto;
use super::index::manager::FolderIndexManager;
use super::{dto::*, edit, folders, fs};
use crate::interfaces::di::Container;
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::{ipc::ApiError, AppError};
use std::sync::Arc;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime, State,
};

/// Carries the open folder's `FolderIndexStatusDto` when the watcher's
/// updates move it. Builds report on `jobs://status`.
pub const FOLDER_CHANGED_EVENT: &str = "explorer://folder-changed";

/// Default result page size when a viewer search omits `max_results`; callers
/// may request larger batches without an arbitrary ceiling.
const DEFAULT_SEARCH_RESULTS: u32 = 200;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> lattice_core::shared::Result<T> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| {
            ApiError::from(AppError::InternalError(format!(
                "Explorer task failed: {e}"
            )))
        })?
        .map_err(ApiError::from)
}

async fn open_safe_explorer_scope(
    root: String,
    data_dir: std::path::PathBuf,
) -> Result<Scope, ApiError> {
    blocking(move || {
        let scope = Scope::open(&root)?;
        lattice_core::shared::fs::confinement::reject_sensitive_root(
            scope.root(),
            Some(&data_dir),
        )?;
        Ok(scope)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_resolve_root(
    path: String,
    container: State<'_, Container>,
) -> Result<ExplorerRootDto, ApiError> {
    let scope = open_safe_explorer_scope(path, container.core.data_dir().to_path_buf()).await?;
    Ok(ExplorerRootDto {
        root: scope.root_string(),
        name: scope.name(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_list_dir(
    root: String,
    path: String,
    container: State<'_, Container>,
) -> Result<ExplorerListingDto, ApiError> {
    let scope = open_safe_explorer_scope(root, container.core.data_dir().to_path_buf()).await?;
    blocking(move || fs::list_dir(&scope, &path)).await
}

/// Raw binary IPC payload for Explorer file previews, exposed to Specta as
/// `ArrayBuffer` (matching `plugin:file|read_file_bytes`).
pub struct ExplorerBinaryResponse(tauri::ipc::Response);

impl ExplorerBinaryResponse {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(tauri::ipc::Response::new(bytes))
    }
}

impl tauri::ipc::IpcResponse for ExplorerBinaryResponse {
    fn body(self) -> tauri::Result<tauri::ipc::InvokeResponseBody> {
        self.0.body()
    }
}

impl specta::Type for ExplorerBinaryResponse {
    fn inline(_type_map: &mut specta::TypeMap, _generics: specta::Generics) -> specta::DataType {
        specta::datatype::GenericType::from(std::borrow::Cow::Borrowed("ArrayBuffer")).into()
    }
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_read_file(
    root: String,
    path: String,
    container: State<'_, Container>,
) -> Result<ExplorerFileDto, ApiError> {
    let scope = open_safe_explorer_scope(root, container.core.data_dir().to_path_buf()).await?;
    blocking(move || fs::read_file(&scope, &path)).await
}

/// Reads raw binary bytes for a file inside an opened Explorer folder root
/// (images, PDFs, DOCX) with Explorer's known-folder, root-containment, and
/// symlink checks.
#[tauri::command]
#[specta::specta]
pub async fn explorer_read_file_bytes(
    root: String,
    path: String,
    container: State<'_, Container>,
) -> Result<ExplorerBinaryResponse, ApiError> {
    let _ = open_safe_explorer_scope(root.clone(), container.core.data_dir().to_path_buf()).await?;
    let bytes = read_known_folder_file_bytes(container.database(), root, path).await?;
    Ok(ExplorerBinaryResponse::new(bytes))
}

async fn read_known_folder_file_bytes(
    database: &lattice_core::shared::persistence::Database,
    root: String,
    path: String,
) -> Result<Vec<u8>, ApiError> {
    let scope = blocking(move || {
        let scope = Scope::open(&root)?;
        lattice_core::shared::fs::confinement::reject_sensitive_root(scope.root(), None)?;
        Ok(scope)
    })
    .await?;
    let known = folders::is_known(database, &scope.root_string())
        .await
        .map_err(ApiError::from)?;
    if !known {
        return Err(ApiError::from(AppError::PermissionDenied(
            "Lattice only reads binary previews from folders you've opened in Explorer."
                .to_string(),
        )));
    }
    blocking(move || fs::read_file_bytes(&scope, &path)).await
}

/// Saves the text of an edited file, if the file is still the version the
/// editor started from (`expected_fingerprint`); otherwise writes nothing and
/// returns the disk's version. Only a folder in the Explorer's list can be
/// written to.
#[tauri::command]
#[specta::specta]
pub async fn explorer_save_file(
    root: String,
    path: String,
    expected_fingerprint: String,
    text: String,
    container: State<'_, Container>,
) -> Result<SaveOutcomeDto, ApiError> {
    let scope = open_safe_explorer_scope(root, container.core.data_dir().to_path_buf()).await?;
    let known = folders::is_known(container.database(), &scope.root_string())
        .await
        .map_err(ApiError::from)?;
    blocking(move || edit::save_file(&scope, known, &path, &expected_fingerprint, &text)).await
}

/// The files in the folder a path from an answer most likely means: the path
/// itself when it exists, else files whose path ends with it, else files of
/// the same name. Empty when none match.
#[tauri::command]
#[specta::specta]
pub async fn explorer_locate_file(
    root: String,
    path: String,
    container: State<'_, Container>,
) -> Result<Vec<String>, ApiError> {
    let scope = open_safe_explorer_scope(root, container.core.data_dir().to_path_buf()).await?;
    blocking(move || fs::locate_file(&scope, &path)).await
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_search(
    root: String,
    query: String,
    regex: bool,
    path_prefix: Option<String>,
    max_results: Option<u32>,
    container: State<'_, Container>,
) -> Result<ExplorerSearchResultDto, ApiError> {
    let scope = open_safe_explorer_scope(root, container.core.data_dir().to_path_buf()).await?;
    blocking(move || {
        fs::search(
            &scope,
            &fs::SearchRequest {
                query: &query,
                regex,
                path_prefix: path_prefix.as_deref(),
                max_results: max_results.unwrap_or(DEFAULT_SEARCH_RESULTS).max(1) as usize,
            },
        )
    })
    .await
}

/// Binds a conversation to a folder (stored canonical) or, with `None`,
/// unbinds it.
#[tauri::command]
#[specta::specta]
pub async fn set_conversation_explorer_root(
    conversation_id: String,
    root: Option<String>,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let canonical = match root {
        Some(root) => Some(
            open_safe_explorer_scope(root, container.core.data_dir().to_path_buf())
                .await?
                .root_string(),
        ),
        None => None,
    };
    folders::bind_thread(container.database(), &conversation_id, canonical.as_deref())
        .await
        .map_err(ApiError::from)
}

/// The app's folder index manager, which the composition root owns.
fn index_manager(container: &Container) -> Result<Arc<FolderIndexManager>, ApiError> {
    container.folder_index().cloned().ok_or_else(|| {
        ApiError::from(AppError::ServiceNotAvailable(
            "The folder index is not available.".into(),
        ))
    })
}

/// Opens the folder's index and starts or resumes indexing it. Any other
/// open folder is closed first. The folder joins the folders list, or moves
/// up it, whether or not its index opens.
///
/// The list is also what says a folder's files may be saved, in Explorer and
/// in Review, which opens its folder here. So the folder is listed first: the
/// index can take a while (it waits for the folder before it to close) or
/// fail, and neither should leave a folder the person is editing unable to
/// save.
#[tauri::command]
#[specta::specta]
pub async fn explorer_index_open(
    root: String,
    container: State<'_, Container>,
) -> Result<FolderIndexStatusDto, ApiError> {
    let scope =
        open_safe_explorer_scope(root.clone(), container.core.data_dir().to_path_buf()).await?;
    if let Err(error) = folders::record_open(container.database(), &scope.root_string()).await {
        tracing::warn!(%error, "Could not record the Explorer folder");
    }
    index_manager(&container)?
        .open(&root)
        .await
        .map_err(ApiError::from)
}

/// Closes the open folder's index: its watcher, task and database.
#[tauri::command]
#[specta::specta]
pub async fn explorer_index_close(container: State<'_, Container>) -> Result<(), ApiError> {
    index_manager(&container)?.close().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_index_status(
    root: String,
    container: State<'_, Container>,
) -> Result<FolderIndexStatusDto, ApiError> {
    let _ = open_safe_explorer_scope(root.clone(), container.core.data_dir().to_path_buf()).await?;
    index_manager(&container)?
        .status(&root)
        .await
        .map_err(ApiError::from)
}

/// Wipes the folder's index and starts over.
#[tauri::command]
#[specta::specta]
pub async fn explorer_index_rebuild(
    root: String,
    container: State<'_, Container>,
) -> Result<FolderIndexStatusDto, ApiError> {
    let _ = open_safe_explorer_scope(root.clone(), container.core.data_dir().to_path_buf()).await?;
    index_manager(&container)?
        .rebuild(&root)
        .await
        .map_err(ApiError::from)
}

/// The folders list: pinned first, then the most recently opened, each with
/// its threads and what its index holds.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folders_list(
    container: State<'_, Container>,
) -> Result<ExplorerFolderListDto, ApiError> {
    let manager = index_manager(&container)?;
    folders::list(container.database(), &manager)
        .await
        .map_err(ApiError::from)
}

/// Renames a folder in the list; an empty name goes back to its own.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_rename(
    root: String,
    name: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    folders::rename(container.database(), &root, &name)
        .await
        .map_err(ApiError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_set_pinned(
    root: String,
    pinned: bool,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    folders::set_pinned(container.database(), &root, pinned)
        .await
        .map_err(ApiError::from)
}

/// Remembers the thread the folder's chat is showing, so reopening the
/// folder lands on it. The thread must be bound to the folder.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_set_last_thread(
    root: String,
    conversation_id: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    folders::remember_thread(container.database(), &root, &conversation_id)
        .await
        .map_err(ApiError::from)
}

/// Sets a folder's system prompt and the space its threads belong to; an
/// empty prompt is none, and General is the default space. The folder's
/// threads move to the space. Returns how many threads moved.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_set_settings(
    root: String,
    instructions: String,
    space_id: String,
    container: State<'_, Container>,
) -> Result<u32, ApiError> {
    let moved = folders::set_settings(container.database(), &root, &instructions, &space_id)
        .await
        .map_err(ApiError::from)?;
    Ok(u32::try_from(moved).unwrap_or(u32::MAX))
}

/// Deletes the folder's own index, closing it first if it is open. The
/// folder stays listed, and the next open builds the index again.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_delete_index(
    root: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    let manager = index_manager(&container)?;
    folders::delete_index(&manager, &root)
        .await
        .map_err(ApiError::from)
}

/// Removes a folder from the list with its own index; with
/// `delete_threads`, its threads too. Returns how many threads were deleted.
#[tauri::command]
#[specta::specta]
pub async fn explorer_folder_remove(
    root: String,
    delete_threads: bool,
    container: State<'_, Container>,
) -> Result<u32, ApiError> {
    let manager = index_manager(&container)?;
    let deleted = folders::remove(
        container.database(),
        container.inner(),
        &manager,
        &root,
        delete_threads,
    )
    .await
    .map_err(ApiError::from)?;
    Ok(u32::try_from(deleted).unwrap_or(u32::MAX))
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("explorer")
        .setup(|app, _api| {
            let container = app.state::<Container>().inner().clone();
            // Registration resumes the builds the last process left running.
            if let Some(manager) = container.folder_index() {
                let window = app.clone();
                manager.on_folder_changed(Arc::new(move |status: &FolderIndexStatusDto| {
                    use tauri::Emitter;
                    if let Err(error) = window.emit(FOLDER_CHANGED_EVENT, status) {
                        tracing::debug!(%error, "Could not publish a folder index update");
                    }
                }));
                tauri::async_runtime::block_on(
                    container.jobs().register_all(vec![manager.job_kind()]),
                );
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            explorer_resolve_root,
            explorer_list_dir,
            explorer_read_file,
            explorer_read_file_bytes,
            explorer_save_file,
            explorer_locate_file,
            explorer_search,
            set_conversation_explorer_root,
            explorer_index_open,
            explorer_index_close,
            explorer_index_status,
            explorer_index_rebuild,
            explorer_folders_list,
            explorer_folder_rename,
            explorer_folder_set_pinned,
            explorer_folder_set_last_thread,
            explorer_folder_set_settings,
            explorer_folder_delete_index,
            explorer_folder_remove
        ])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::persistence::Database;
    use lattice_core::shared::ErrorCode;

    #[tokio::test]
    async fn explorer_read_file_bytes_rejects_unopened_folder_and_allows_opened_folder() {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        let db = Database::new(pool);
        let folder = tempfile::tempdir().unwrap();
        let payload = b"\x89PNG\r\n\x1a\nhello-preview";
        std::fs::write(folder.path().join("diagram.png"), payload).unwrap();
        let root = folder.path().to_str().unwrap().to_owned();

        // Unopened folder must be refused even when the file exists inside it.
        let err = read_known_folder_file_bytes(&db, root.clone(), "diagram.png".to_owned())
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::PermissionDenied);

        // Once opened in Explorer, reading bytes inside that folder succeeds.
        let scope = Scope::open(&root).unwrap();
        folders::record_open(&db, &scope.root_string())
            .await
            .unwrap();
        let bytes = read_known_folder_file_bytes(&db, root, "diagram.png".to_owned())
            .await
            .unwrap();
        assert_eq!(bytes, payload);
    }
}
