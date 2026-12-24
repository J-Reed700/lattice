//! LLM / model-management feature dependency injection.

use crate::features::llm::engine::sidecar_manager::{SidecarRegistry, SidecarRuntime};
use crate::features::llm::engine::system::BackendDevices;
use crate::features::llm::instances::{
    ContextFit, GpuBudget, LearningShortfall, LoadedInstance, SidecarBudget,
};
use crate::features::llm::loading::ModelLoader;
use crate::features::llm::warmup::{
    RoleWarmupDto, WarmupEventSink, WarmupOutcome, WarmupRole, WarmupTicket,
};
use std::sync::Arc;

use crate::features::llm::use_cases::{
    CheckModelDownloadedUseCase, DeleteModelUseCase, DownloadModelUseCase,
    GetAvailableModelsUseCase, GetModelPathUseCase, GetSystemCapabilitiesUseCase,
    ListDownloadedModelsUseCase,
};
use crate::infrastructure::adapters::fs::tokio_checksum::TokioChecksumAdapter;
use crate::infrastructure::adapters::fs::TokioFileSystemAdapter;
use crate::infrastructure::adapters::system_info::SystemInfoAdapter;
use crate::infrastructure::file_system::FileSystemAdapter;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::active_models::ActiveModels;
use lattice_core::application::ports::download_manager::DownloadManager;
use lattice_core::application::ports::llm_port::{
    InvalidationCause, ModelRequirements, ModelRole, OptionalLlmLoader, PinnedModel,
};
use lattice_core::application::ports::{
    CredentialsPort, FileSystemPort, LLMPort, ModelCatalogPort, ModelStoragePort, SystemInfoPort,
};
use lattice_core::domain::conversation::ChatModelChoice;
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::domain::ports::file_access::{ChecksumService, FileSystemAccess};
use lattice_core::domain::repositories::downloaded_model_repository::DownloadedModelRepository as DownloadedModelRepositoryPort;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::until_cancelled;

mod roles;

use roles::{ModelRequest, ModelSelection, RoleModels};

#[derive(Clone)]
pub struct LlmDi {
    pub get_system_capabilities_use_case: Arc<GetSystemCapabilitiesUseCase>,
    pub get_available_models_use_case: Arc<GetAvailableModelsUseCase>,
    pub check_model_downloaded_use_case: Arc<CheckModelDownloadedUseCase>,
    pub get_model_path_use_case: Arc<GetModelPathUseCase>,
    pub download_model_use_case: Arc<DownloadModelUseCase>,
    pub delete_model_use_case: Arc<DeleteModelUseCase>,
    pub list_models_use_case: Arc<ListDownloadedModelsUseCase>,
}

/// The ports the model use cases run on. The composition root builds the
/// downloaded-model store, the catalog and the one download manager, and
/// shares them with everything else that needs them.
pub struct LlmPorts {
    pub model_storage: Arc<dyn ModelStoragePort>,
    pub downloaded_models: Arc<dyn DownloadedModelRepositoryPort>,
    pub download_manager: Arc<dyn DownloadManager>,
    pub model_catalog: Arc<dyn ModelCatalogPort>,
}

pub fn build(
    database: Database,
    credentials: Arc<dyn CredentialsPort>,
    backend_devices: Arc<BackendDevices>,
    ports: LlmPorts,
) -> LlmDi {
    let LlmPorts {
        model_storage,
        downloaded_models,
        download_manager,
        model_catalog,
    } = ports;

    let system_info = Arc::new(SystemInfoAdapter::new(backend_devices)) as Arc<dyn SystemInfoPort>;

    let file_system = Arc::new(FileSystemAdapter::new()) as Arc<dyn FileSystemPort>;
    let checksum_service = Arc::new(TokioChecksumAdapter) as Arc<dyn ChecksumService>;
    let file_system_access = Arc::new(TokioFileSystemAdapter) as Arc<dyn FileSystemAccess>;

    let get_system_capabilities_use_case = Arc::new(GetSystemCapabilitiesUseCase::new(system_info));
    let get_available_models_use_case =
        Arc::new(GetAvailableModelsUseCase::new(model_catalog.clone()));
    let check_model_downloaded_use_case =
        Arc::new(CheckModelDownloadedUseCase::new(model_storage.clone()));
    let get_model_path_use_case = Arc::new(GetModelPathUseCase::new(
        check_model_downloaded_use_case.clone(),
        model_storage.clone(),
    ));
    let download_model_use_case = Arc::new(DownloadModelUseCase::new(
        model_catalog,
        model_storage.clone(),
        download_manager,
        file_system,
        credentials,
        checksum_service,
        file_system_access,
        database,
    ));
    let delete_model_use_case = Arc::new(DeleteModelUseCase::new(
        model_storage.clone(),
        downloaded_models,
    ));
    let list_models_use_case = Arc::new(ListDownloadedModelsUseCase::new(model_storage));

    LlmDi {
        get_system_capabilities_use_case,
        get_available_models_use_case,
        check_model_downloaded_use_case,
        get_model_path_use_case,
        download_model_use_case,
        delete_model_use_case,
        list_models_use_case,
    }
}

/// Extracts the [`SidecarRuntime`] handles managed on `app`.
pub fn sidecar_runtime_from_app(app: &tauri::AppHandle) -> SidecarRuntime {
    use tauri::Manager;
    let registry = app
        .try_state::<Arc<SidecarRegistry>>()
        .map(|state| Arc::clone(&*state));
    let background = app
        .try_state::<Arc<lattice_core::shared::runtime::background::BackgroundTasks>>()
        .map(|state| Arc::clone(&*state));
    SidecarRuntime::new(registry, background)
}

/// Shutdown's sidecar sweep: kills every child in the app's registry and
/// returns how many, or `None` when no registry is managed.
pub fn kill_registered_sidecars(app: &tauri::AppHandle) -> Option<usize> {
    use tauri::Manager;
    app.try_state::<Arc<SidecarRegistry>>()
        .map(|registry| registry.kill_all())
}

struct TauriWarmupEventSink(tauri::AppHandle);

impl WarmupEventSink for TauriWarmupEventSink {
    fn emit(&self, status: &RoleWarmupDto) {
        use tauri::Emitter;
        if let Err(e) = self.0.emit("model:warmup-status", status) {
            tracing::warn!(
                role = status.role.as_str(),
                phase = ?status.phase,
                error = %e,
                "Failed to emit warmup status event"
            );
        }
    }
}

/// LLM's registrar surface on `Container`.
///
/// Which model each role runs on, the loaded instances and their
/// invalidation live here; the `Container` only owns the instances and the
/// `AppHandle` that the sidecar runtime handles and warm-up events come from.
impl Container {
    /// Returns the stored AppHandle, if any.
    fn app_handle(&self) -> Option<tauri::AppHandle> {
        self.app_handle.clone()
    }

    pub(crate) fn sidecar_runtime(&self) -> Option<SidecarRuntime> {
        self.app_handle.as_ref().map(sidecar_runtime_from_app)
    }

    fn model_loader(&self) -> ModelLoader {
        ModelLoader::new(
            self.ai.downloaded_models(),
            self.ai.active_models(),
            self.sidecar_runtime(),
            self.llm_runtime.clone(),
            self.credentials(),
        )
    }

    fn role_models(&self) -> RoleModels {
        RoleModels {
            instances: Arc::clone(&self.llm_instances),
            loader: Arc::new(self.model_loader()),
            budget: Arc::new(SidecarBudget::new(
                self.sidecar_runtime(),
                self.llm_runtime.clone(),
            )),
            settings: Arc::clone(self.system.settings_repo()),
        }
    }

    /// What a chat on the Settings default and utility work run on now.
    pub async fn default_and_utility_models(&self) -> Result<ActiveModels> {
        self.role_models().active_models().await
    }

    /// The model `request` asks for, pinned for its work.
    pub(crate) async fn llm_for(&self, request: &ModelRequest) -> Result<PinnedModel> {
        self.role_models().llm_for(request).await
    }

    /// The model a turn in `conversation_id` runs on, pinned for the turn:
    /// `request_override`, else the chat's choice, else the Settings default.
    pub async fn chat_llm_for(
        &self,
        conversation_id: &str,
        request_override: Option<&ModelRef>,
        requirements: ModelRequirements,
    ) -> Result<PinnedModel> {
        let (choice, title) = chat_model_choice(self.database(), conversation_id).await?;
        self.llm_for(&ModelRequest {
            role: ModelRole::Chat,
            selection: ModelSelection::Chat {
                choice,
                request_override: request_override.cloned(),
            },
            requirements,
            work: title,
            conversation_id: Some(conversation_id.to_owned()),
        })
        .await
    }

    /// The Learning model, pinned for one job. Never a chat's choice or the
    /// chat default: unset, learning work refuses.
    pub async fn learning_llm(&self, requirements: ModelRequirements) -> Result<PinnedModel> {
        self.llm_for(&ModelRequest {
            role: ModelRole::Learning,
            selection: ModelSelection::Learning,
            requirements,
            work: String::new(),
            conversation_id: None,
        })
        .await
    }

    /// The Verifier model, pinned for one lesson audit (lesson claim review
    /// §14). Never another role's model: unset, or a cloud model with no key
    /// saved, and the audit refuses. Never prewarmed; a cloud Verifier is a
    /// client, not a sidecar.
    pub async fn verifier_llm(&self, requirements: ModelRequirements) -> Result<PinnedModel> {
        self.llm_for(&ModelRequest {
            role: ModelRole::Verifier,
            selection: ModelSelection::Verifier,
            requirements,
            work: String::new(),
            conversation_id: None,
        })
        .await
    }

    /// The Verifier model named in Settings, unloaded: what an audit's
    /// consent is checked against before anything is sent.
    pub async fn verifier_model(&self) -> Result<Option<ModelRef>> {
        Ok(self
            .system
            .settings_repo()
            .get_all()
            .await
            .map_err(|e| AppError::InvalidConfig(format!("Failed to load settings: {e}")))?
            .llm
            .verifier_model)
    }

    /// The Learning checker's recorded name, without starting a server or
    /// making a provider request. Local sidecars identify by the GGUF stem.
    pub async fn learning_checker_name(&self) -> Result<Option<String>> {
        let settings = self.system.settings_repo().get_all().await?;
        match settings.llm.learning_model {
            None => Ok(None),
            Some(ModelRef::Local { model_id }) => Ok(self
                .ai
                .downloaded_models()
                .find_by_model_id(&model_id)
                .await?
                .and_then(|row| {
                    row.loadable_path().map(|path| {
                        std::path::Path::new(path)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .unwrap_or("local")
                            .to_owned()
                    })
                })),
            Some(
                ModelRef::Ollama { model }
                | ModelRef::LlamaCpp { model }
                | ModelRef::Cloud { model, .. },
            ) => Ok(Some(model)),
        }
    }

    /// The Settings default chat model, for work that belongs to no chat.
    pub async fn default_chat_llm(&self) -> Result<Arc<dyn LLMPort>> {
        Ok(self.pinned_default_chat_llm().await?.llm)
    }

    /// The Settings default chat model with what it resolved to, for work
    /// that belongs to no chat and reports which model served it.
    pub async fn pinned_default_chat_llm(&self) -> Result<PinnedModel> {
        self.llm_for(&ModelRequest::default_chat()).await
    }

    /// The router model, loaded through the same instances as every role.
    pub async fn get_or_load_router_llm(&self) -> Result<Arc<dyn LLMPort>> {
        self.role_models().router_llm().await
    }

    /// Get the utility LLM if one is configured.
    pub async fn get_or_load_utility_llm(&self) -> Result<Option<Arc<dyn LLMPort>>> {
        (self.utility_llm_loader())().await
    }

    /// The model for work the user did not ask for, when using one loads
    /// nothing on this machine; else `None`.
    pub async fn unprompted_llm(&self) -> Result<Option<Arc<dyn LLMPort>>> {
        self.role_models().unprompted_llm().await
    }

    /// Bind only the dependencies needed by lazy utility-model consumers.
    pub(crate) fn utility_llm_loader(&self) -> OptionalLlmLoader {
        let models = self.role_models();
        Arc::new(move || {
            let models = models.clone();
            Box::pin(async move { models.utility_llm().await })
        })
    }

    /// Stop handing out the loaded models `cause` makes stale. Work that holds
    /// one keeps it until it ends; nothing in Settings changes.
    pub fn invalidate_llm_instances(&self, cause: InvalidationCause) {
        self.llm_instances.invalidate(&cause);
    }

    /// Every model loaded now, with who holds it.
    pub(crate) fn loaded_models(&self) -> Vec<LoadedInstance> {
        self.llm_instances.snapshot()
    }

    /// Manually offload every idle loaded instance of local `model_id`.
    pub(crate) fn unload_local_model(&self, model_id: &str) -> Result<bool> {
        self.llm_instances.unload_local_model(model_id)
    }

    /// The last learning work refused because the Learning model's window
    /// was too small, while that model has not covered the window since.
    pub(crate) fn learning_shortfall(&self) -> Option<LearningShortfall> {
        self.llm_instances.learning_shortfall()
    }

    /// The largest window the local model at `path` fits this machine's
    /// memory at now, beside the models loaded. A hint shown next to its
    /// context setting; a saved window is never changed from it.
    pub(crate) async fn context_fit(&self, path: &std::path::Path) -> ContextFit {
        SidecarBudget::new(self.sidecar_runtime(), self.llm_runtime.clone())
            .context_fit(path)
            .await
    }

    /// Load the Learning model ahead of the first learning job, reporting
    /// `model:warmup-status { role: "learning" }`. A failure is reported and
    /// changes no setting.
    pub async fn warm_up_learning_model(&self) -> Result<()> {
        let ticket = self.begin_warmup(WarmupRole::Learning);
        match self.learning_llm(ModelRequirements::default()).await {
            Ok(pinned) => {
                ticket.finish(WarmupOutcome::Ready {
                    degraded: pinned.degraded,
                });
                Ok(())
            }
            Err(error) => {
                let message = match &error {
                    AppError::AiModelsNotInstalled(message)
                    | AppError::InvalidConfig(message)
                    | AppError::WindowTooSmall(message)
                    | AppError::ModelLoadFailed(message)
                    | AppError::ServiceNotAvailable(message) => message.clone(),
                    _ => error.to_string(),
                };
                ticket.finish(WarmupOutcome::Failed(message));
                Err(error)
            }
        }
    }

    /// Records a warm-up of `role` on the board and announces it; the ticket
    /// ends it.
    pub(crate) fn begin_warmup(&self, role: WarmupRole) -> WarmupTicket {
        let sink = self
            .app_handle()
            .map(|app| Arc::new(TauriWarmupEventSink(app)) as Arc<dyn WarmupEventSink>);
        WarmupTicket::begin(Arc::clone(&self.warmups), sink, role)
    }

    /// Loads the embedding model in the background at boot, reporting
    /// `model:warmup-status { role: "embedding" }`. Errors never propagate.
    ///
    /// The chat and utility models are not loaded here. A local one can take
    /// most of this machine's memory, so each loads for the first work that
    /// needs it, never because the app was opened. The embedding model is far
    /// smaller and used nearly everywhere, and library search reads the loaded
    /// one without loading it.
    ///
    /// Also preflights the bundled llama-server builds, whether or not a
    /// local model is active, so every log says whether local models can
    /// run on this machine.
    pub fn prewarm_embedding_model(&self, app_handle: tauri::AppHandle) {
        use tauri::Manager;
        let background = self.core.background();
        let sidecar_runtime = sidecar_runtime_from_app(&app_handle);
        crate::features::llm::engine::sidecar_manager::spawn_binary_preflight(
            &sidecar_runtime,
            Arc::clone(&self.llm_runtime.devices),
            background,
        );
        let cancel = background.token();
        let _ = background.spawn(async move {
            if cancel.is_cancelled() {
                return;
            }
            let Some(container) = app_handle.try_state::<Container>() else {
                tracing::warn!("prewarm: Container not in Tauri state yet");
                return;
            };
            let ticket = container.begin_warmup(WarmupRole::Embedding);
            let started = std::time::Instant::now();
            // Cancellation stops the prewarm waiter. Any sidecar whose
            // startup already crossed the process boundary is still
            // registered with SidecarRegistry, whose closed admission
            // kills late registrations during shutdown.
            let Some(loaded) = until_cancelled(&cancel, container.get_or_load_embedding()).await
            else {
                return;
            };
            if cancel.is_cancelled() {
                return;
            }
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let role = WarmupRole::Embedding.as_str();
            let outcome = match loaded {
                Ok(_) => WarmupOutcome::Ready { degraded: None },
                Err(error) => WarmupOutcome::from_load_error(error),
            };
            match &outcome {
                WarmupOutcome::Ready { .. } => {
                    tracing::info!(role, elapsed_ms, "prewarm: ready")
                }
                WarmupOutcome::Skipped => {
                    tracing::info!(role, "prewarm: no active model — skipped")
                }
                WarmupOutcome::Failed(msg) => {
                    tracing::warn!(role, error = %msg, "prewarm: failed")
                }
            }
            ticket.finish(outcome);
        });
    }

    pub fn get_system_capabilities_use_case(&self) -> Arc<GetSystemCapabilitiesUseCase> {
        Arc::clone(self.ai.get_system_capabilities_use_case())
    }

    pub fn get_available_models_use_case(&self) -> Arc<GetAvailableModelsUseCase> {
        Arc::clone(self.ai.get_available_models_use_case())
    }

    pub fn check_model_downloaded_use_case(&self) -> Arc<CheckModelDownloadedUseCase> {
        Arc::clone(self.ai.check_model_downloaded_use_case())
    }

    pub fn get_model_path_use_case(&self) -> Arc<GetModelPathUseCase> {
        Arc::clone(self.ai.get_model_path_use_case())
    }

    pub fn download_model_use_case(&self) -> Arc<DownloadModelUseCase> {
        Arc::clone(self.ai.download_model_use_case())
    }

    pub fn delete_model_use_case(&self) -> Arc<DeleteModelUseCase> {
        Arc::clone(self.ai.delete_model_use_case())
    }

    pub fn list_models_use_case(&self) -> Arc<ListDownloadedModelsUseCase> {
        Arc::clone(self.ai.list_models_use_case())
    }
}

/// The chat's own model choice and its title, read from the row that holds
/// them. No choice is the Settings default, live.
async fn chat_model_choice(
    database: &Database,
    conversation_id: &str,
) -> Result<(ChatModelChoice, String)> {
    let (choice, title) = super::repository::chat_model_row(database, conversation_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Conversation {conversation_id} not found")))?;
    Ok((
        ChatModelChoice::from_column(conversation_id, choice.as_deref())?,
        title,
    ))
}
