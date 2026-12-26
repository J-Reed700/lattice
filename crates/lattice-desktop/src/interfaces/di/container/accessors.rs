//! The cross-cutting core accessors: DB pool/connection, security context,
//! file-access config, and the data-dir-derived paths.

use super::Container;
use crate::infrastructure::security::{FileAccessConfig, SecurityContext};
use lattice_core::shared::persistence::Database;
use std::path::PathBuf;
use std::sync::Arc;

impl Container {
    pub fn database(&self) -> &Database {
        self.core.database()
    }

    pub fn settings_repository(
        &self,
    ) -> &Arc<dyn lattice_core::application::ports::SettingsRepositoryPort> {
        self.system.settings_repo()
    }

    pub fn jobs(&self) -> &Arc<lattice_core::shared::runtime::jobs::JobRuntime> {
        &self.runtime().jobs
    }

    pub fn content_edits(&self) -> &Arc<lattice_core::shared::edits::ContentEdits> {
        &self.services().content_edits
    }

    /// Trigger notifying the Memory Hub spoke uplink and memory-forwarding
    /// jobs. Defaults to a no-op until startup registers the hub job handlers.
    pub fn hub_spoke_trigger(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort> {
        self.runtime().hub_spoke_trigger.current()
    }

    /// Installs the live [`HubSpokeTriggerPort`] implementation during startup.
    pub fn set_hub_spoke_trigger(
        &self,
        trigger: Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort>,
    ) {
        self.runtime().hub_spoke_trigger.replace(trigger);
    }

    /// Shut until startup finds that this database owns the files under the
    /// lattice home. Every sweep that deletes a file because no row names it
    /// reads this one gate.
    pub fn sweep_gate(&self) -> &Arc<lattice_core::shared::fs::SweepGate> {
        &self.runtime().sweep_gate
    }

    /// The one registry of in-flight learning outline runs: the commands
    /// that start or stop a run all consult this same map.
    pub fn outline_run_registry(
        &self,
    ) -> Arc<crate::features::learning::outline_progress::OutlineRunRegistry> {
        Arc::clone(&self.runtime().outline_run_registry)
    }

    /// The one registry of learning outline drafts in use: generation,
    /// repair and acceptance of a draft all consult this same set.
    pub fn draft_run_registry(
        &self,
    ) -> Arc<crate::features::learning::outline_draft::DraftRunRegistry> {
        Arc::clone(&self.runtime().draft_run_registry)
    }

    /// The one registry of executing learning practical runs: the commands
    /// that start or cancel a run all consult this same map.
    pub fn practical_run_registry(
        &self,
    ) -> Arc<crate::features::learning::practical_runs::PracticalRunRegistry> {
        Arc::clone(&self.runtime().practical_run_registry)
    }

    pub fn folder_index(
        &self,
    ) -> Option<&Arc<crate::features::explorer::index::manager::FolderIndexManager>> {
        self.services().folder_index.as_ref()
    }

    /// Every course's evidence index; `None` in test fixtures.
    pub fn course_indexes(
        &self,
    ) -> Option<&Arc<crate::features::learning::references::course_index::CourseIndexes>> {
        self.services().course_indexes.as_ref()
    }

    pub fn security_context(&self) -> &Arc<SecurityContext> {
        self.core.security_context()
    }

    /// Get file access configuration (for secure path validation)
    ///
    /// Returns Arc-wrapped FileAccessConfig for use by file operation use cases.
    /// This enforces path validation against allowed_roots (lattice + indexed directories).
    pub fn file_access_config(&self) -> Arc<FileAccessConfig> {
        Arc::clone(self.core.file_access_config())
    }

    /// The search reranker, shared with hybrid search.
    pub fn reranker(&self) -> Arc<crate::features::search::engine::llama_reranker::LlamaReranker> {
        Arc::clone(self.search.reranker())
    }

    /// Get the models directory path
    ///
    /// Returns the path where AI models are stored (app_data_dir/models)
    /// This path is consistent with get_model_dir() in lib.rs
    pub fn models_path(&self) -> PathBuf {
        self.core.data_dir().join("models")
    }

    /// The probe that builds this computer's profile for the model recommender, reading the
    /// device list the runtime already probed.
    pub fn machine_profile_probe(
        &self,
    ) -> std::sync::Arc<dyn crate::features::model_management::recommend::MachineProfileProbe> {
        std::sync::Arc::new(
            crate::features::model_management::machine_probe::SidecarMachineProfileProbe::new(
                std::sync::Arc::clone(&self.engines().llm_runtime.devices),
                self.runtime().app_handle.clone(),
                self.models_path(),
            ),
        )
    }

    /// Reads and keeps the GGUF headers of Hugging Face files, so a catalog row's fit is judged from
    /// the file itself.
    pub fn gguf_header_source(
        &self,
    ) -> lattice_core::shared::error::Result<
        std::sync::Arc<crate::features::model_management::header_source::HuggingFaceHeaderSource>,
    > {
        let cache = dirs::cache_dir()
            .map(|path| path.join("lattice"))
            .unwrap_or_else(|| self.core.data_dir().join("cache"))
            .join("gguf-headers");
        crate::features::model_management::header_source::HuggingFaceHeaderSource::new(cache)
            .map(std::sync::Arc::new)
    }

    /// Reads what a local model file records about itself in its header.
    pub fn model_file_inspector(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::ModelFileInspector> {
        Arc::new(crate::features::llm::engine::gguf_metadata::GgufFileInspector)
    }

    /// Get the backups directory path.
    ///
    /// Must stay in agreement with `BackupAdapter`, which derives the same
    /// location from the database path and refuses to *write* a backup
    /// anywhere else. Restore confines its *source* to this directory for the
    /// mirror-image reason: the database file it swaps in becomes the app's
    /// entire state, so accepting an arbitrary path lets a caller inject
    /// documents, settings and model rows wholesale.
    pub fn backups_path(&self) -> PathBuf {
        self.core.data_dir().join("backups")
    }

    /// Get the exports directory path.
    ///
    /// Destination for user-initiated exports. Confining writes here keeps
    /// export commands from doubling as an arbitrary-write primitive for the
    /// webview. If exporting to a user-chosen location is wanted, route it
    /// through a native save dialog so the *user*, not the renderer, picks
    /// the path.
    pub fn exports_path(&self) -> PathBuf {
        self.core.data_dir().join("exports")
    }

    /// Recompute which directories file-read IPC is allowed to reach: the
    /// app's own folders, the vault, and every indexed or watched
    /// folder. Run at startup; every settings write runs it through
    /// `ContainerSettingsSideEffects`.
    pub async fn refresh_allowed_roots(&self) -> lattice_core::shared::error::Result<()> {
        self.runtime().allowed_roots.refresh().await
    }
}
