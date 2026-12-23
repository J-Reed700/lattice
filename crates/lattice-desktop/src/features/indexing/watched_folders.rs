//! Importing what appears in the folders the user asked Lattice to watch.
//!
//! Each folder in `settings.indexing.indexed_paths` is followed by a task of
//! its own while `auto_index_new_files` is on: a pass over the whole folder
//! first, which picks up what was added while nothing was watching, then each
//! change as the file system reports it. What a file became is kept in
//! `watched_files`, so a pass imports only what is new.
//!
//! A file is imported once. One deleted from disk stays in the library, and
//! one the user removed from the library stays out of it.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::features::indexing::commands::chunk_tokens_for;
use crate::features::indexing::note_index_sink::EmbeddingReadiness;
use crate::features::indexing::use_cases::IndexRuns;
use crate::infrastructure::persistence::repositories::watched_files::WatchedFileRepository;
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::ports::SettingsReaderPort;
use lattice_core::shared::fs::roots::resolve_vault_root;
use lattice_core::shared::runtime::background::BackgroundTasks;

mod follow;

#[cfg(test)]
mod tests;

/// What the settings ask to have watched, and how to import it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WatchPlan {
    folders: Vec<PathBuf>,
    exclude_patterns: Vec<String>,
    chunk_tokens: usize,
    /// Folders a watched one may contain that are never imported from: the
    /// app's own, and the notes it mirrors, which reach the library by
    /// themselves.
    left_out: Vec<PathBuf>,
}

impl WatchPlan {
    fn from_settings(settings: SettingsDto, app_folders: &[PathBuf]) -> Self {
        let mut left_out = app_folders.to_vec();
        if settings.vault.enabled {
            left_out.extend(
                resolve_vault_root(&settings.vault.vault_path).map(|vault| vault.join("notes")),
            );
        }
        let indexing = settings.indexing;
        let folders = if indexing.auto_index_new_files {
            deduplicate_folders(
                indexing
                    .indexed_paths
                    .into_iter()
                    .map(PathBuf::from)
                    .collect(),
            )
        } else {
            Vec::new()
        };
        Self {
            folders,
            exclude_patterns: indexing.exclude_patterns,
            chunk_tokens: chunk_tokens_for(indexing.chunk_size),
            left_out,
        }
    }
}

/// Collapse duplicate, trailing-slash, symlink-aliased, and nested watched
/// folders so no two watchers overlap on the same subtree.
fn deduplicate_folders(folders: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut resolved: Vec<PathBuf> = folders
        .into_iter()
        .map(|folder| follow::resolved_or_ancestor(&folder))
        .collect();
    resolved.sort_by_key(|path| path.components().count());
    let mut unique: Vec<PathBuf> = Vec::with_capacity(resolved.len());
    for candidate in resolved {
        if !unique.iter().any(|root| candidate.starts_with(root)) {
            unique.push(candidate);
        }
    }
    unique
}

/// Follows the watched folders, and keeps to the settings as they change.
pub struct WatchedFolders {
    settings: Arc<dyn SettingsReaderPort>,
    runs: Arc<IndexRuns>,
    files: WatchedFileRepository,
    background: Arc<BackgroundTasks>,
    app_folders: Vec<PathBuf>,
    /// Set by [`Self::start`]; nothing is watched before that.
    embedding: OnceLock<Arc<dyn EmbeddingReadiness>>,
    watching: Mutex<Option<Watching>>,
}

/// The plan being followed, and what stops its tasks.
struct Watching {
    plan: WatchPlan,
    cancel: CancellationToken,
}

impl WatchedFolders {
    pub fn new(
        settings: Arc<dyn SettingsReaderPort>,
        runs: Arc<IndexRuns>,
        files: WatchedFileRepository,
        background: Arc<BackgroundTasks>,
        app_folders: Vec<PathBuf>,
    ) -> Self {
        Self {
            settings,
            runs,
            files,
            background,
            app_folders,
            embedding: OnceLock::new(),
            watching: Mutex::new(None),
        }
    }

    /// Begin watching, in the background. The app calls this once it is up; a
    /// container built without it, as the evals and tests do, never imports by
    /// itself.
    pub fn start(self: &Arc<Self>, embedding: Arc<dyn EmbeddingReadiness>) {
        if self.embedding.set(embedding).is_err() {
            return;
        }
        let watched = Arc::clone(self);
        self.background
            .spawn(async move { watched.reconfigure().await });
    }

    /// Follow the settings as they are now. When the plan has not changed, the
    /// running tasks are left alone; otherwise the previous tasks are cancelled
    /// before the new set is spawned.
    pub async fn reconfigure(&self) {
        let Some(embedding) = self.embedding.get() else {
            return;
        };
        let mut watching = self.watching.lock().await;
        let plan = match self.settings.current_settings().await {
            Ok(settings) => WatchPlan::from_settings(settings, &self.app_folders),
            Err(error) => {
                tracing::warn!(%error, "Could not read which folders to watch");
                return;
            }
        };
        if watching.as_ref().is_some_and(|now| now.plan == plan) {
            return;
        }
        if let Some(before) = watching.take() {
            before.cancel.cancel();
        }
        let cancel = self.background.token().child_token();
        for root in &plan.folders {
            let folder = follow::WatchedFolder {
                root: root.clone(),
                plan: plan.clone(),
                runs: Arc::clone(&self.runs),
                files: self.files.clone(),
                embedding: Arc::clone(embedding),
                cancel: cancel.clone(),
            };
            self.background.spawn(folder.run());
        }
        tracing::info!(
            folders = plan.folders.len(),
            "Watching folders for new files"
        );
        *watching = Some(Watching { plan, cancel });
    }
}
