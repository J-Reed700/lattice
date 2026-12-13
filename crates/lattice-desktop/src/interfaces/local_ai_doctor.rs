//! Composition-root orchestrator for Local AI Diagnostics ("Doctor") and live
//! zero-restart Reconnect & Reload recovery.
//!
//! Lives in `interfaces` (beside `settings_side_effects`) because it composes
//! across `llm`, `embedding`, `search`, `summaries`, and `health` via
//! `Container`, while delegating pure scoring/evaluation rules to
//! `crate::features::health::doctor`.

use chrono::Utc;
use lattice_core::application::contracts::settings::{LLMProvider, LLMSettingsDto};
use lattice_core::application::ports::llm_port::RemoteServer;
use lattice_core::application::ports::{LoadedEmbeddingModelPort, VectorSearchPort};
use lattice_core::application::services::chat_model_resolution::{
    cloud_provider_id, cloud_provider_name,
};
use lattice_core::application::services::credentials::{cloud_api_key, remote_auth};
use lattice_core::domain::models::downloaded::ModelLocation;
use lattice_core::domain::models::model_ref::{CloudProvider, ModelRef};
use lattice_core::shared::error::WithCauses;
use lattice_core::shared::http::reqwest_client_builder;
use std::time::Duration;

use crate::features::health::doctor::{
    build_hardware_diagnostics, compute_overall_status, describe_compression, evaluate_local_chat,
    evaluate_vector_index, ollama_model_matches, HardwareFacts,
};
use crate::features::health::plugin::types::{
    DiagnosticSeverity, EmbeddingRuntimeDiagnostics, HardwareDiagnostics, LoadedRuntimeModel,
    LocalAiDiagnostics, ModelRuntimeDiagnostics, SidecarDiagnostics, VectorIndexDiagnostics,
};
use crate::features::llm::engine::sidecar_manager::{
    probe_sidecar_binary, SidecarBinary, SidecarProbeStatus,
};
use crate::features::llm::engine::system::{
    detect_capabilities, detect_capabilities_with_app, GPUVendor, Platform, SystemCapabilities,
};
use crate::features::llm::instances::LoadedInstance;
use crate::interfaces::di::Container;

const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

impl Container {
    /// Run a full Local AI Diagnostics ("Doctor") inspection without mutating state.
    pub async fn collect_local_ai_diagnostics(
        &self,
        force_fresh_sidecar: bool,
    ) -> LocalAiDiagnostics {
        let app = self.app_handle.clone();
        let capabilities = match &app {
            Some(handle) => detect_capabilities_with_app(handle, &self.llm_runtime.devices).await,
            None => detect_capabilities().await,
        };
        let hardware = hardware_from_capabilities(&capabilities);

        let sidecar_probe =
            probe_sidecar_binary(app.as_ref(), SidecarBinary::Primary, force_fresh_sidecar).await;
        let sidecar = map_sidecar_probe(&sidecar_probe);

        let settings = self.get_settings_use_case().execute().await.ok();
        let llm_settings = settings.as_ref().map(|s| s.llm.clone()).unwrap_or_default();

        let loaded_instances = self.loaded_models();
        let loaded_runtime_models: Vec<LoadedRuntimeModel> = loaded_instances
            .iter()
            .map(|inst| LoadedRuntimeModel {
                name: inst.name.clone(),
                provider: inst.provider.clone(),
                context_tokens: inst.context_tokens,
                in_flight: inst.in_flight,
                degraded: inst.degraded.clone(),
            })
            .collect();

        let chat_model = inspect_chat_model(self, &llm_settings, &sidecar, &loaded_instances).await;
        let (embedding_model, vector_index) = inspect_embedding_and_index(self, &sidecar).await;
        let overall_status =
            compute_overall_status(&sidecar, &chat_model, &embedding_model, &vector_index);

        LocalAiDiagnostics {
            overall_status,
            checked_at: Utc::now().to_rfc3339(),
            hardware,
            sidecar,
            chat_model,
            embedding_model,
            vector_index,
            loaded_runtime_models,
        }
    }

    /// 1-click zero-restart self-healing recovery: clears stale caches,
    /// re-probes hardware & sidecar, reloads active embedding model +
    /// hot-rebinds the vector index, syncs the summary tier, and warms up the
    /// active chat model.
    pub async fn reconnect_local_ai(&self) -> LocalAiDiagnostics {
        tracing::info!("Doctor: starting zero-restart Local AI reconnect & reload");

        self.reset_local_ai_runtime_caches();
        if let Some(app) = self.app_handle.clone() {
            let _ = self.llm_runtime.devices.refresh(&app).await;
        }

        self.invalidate_embedding_cache();
        let settings = self.get_settings_use_case().execute().await.ok();
        let search_settings = settings
            .as_ref()
            .map(|s| s.search.clone())
            .unwrap_or_default();

        match self.active_models().get_active_embedding_model().await {
            Ok(Some(active_embed)) => {
                if let Ok(port) = self.get_or_load_embedding().await {
                    if port.load_failure().is_none() {
                        let compression = crate::interfaces::di::modules::search::resolve_vector_compression_for_model(
                            &search_settings,
                            Some(active_embed.model_id()),
                            Some(port.dimension()),
                        );
                        if let Err(error) = self
                            .search
                            .runtime_index()
                            .bind_with_compression(port.as_ref(), Some(compression))
                            .await
                        {
                            tracing::warn!(%error, "Doctor: vector index hot-rebind failed during reconnect");
                        }
                    }
                }
            }
            Ok(None) => {
                self.search.runtime_index().unbind().await;
            }
            Err(error) => {
                tracing::warn!(%error, "Doctor: failed reading active embedding model during reconnect");
            }
        }

        self.query_cache().clear();
        if let Err(error) = self
            .sync_summary_tier(search_settings.summary_index_enabled)
            .await
        {
            tracing::warn!(%error, "Doctor: failed syncing summary tier during reconnect");
        }

        if let Err(error) = self.pinned_default_chat_llm().await {
            tracing::info!(%error, "Doctor: default chat warm-up did not succeed (reported in diagnostics)");
        }

        self.collect_local_ai_diagnostics(true).await
    }
}

fn hardware_from_capabilities(caps: &SystemCapabilities) -> HardwareDiagnostics {
    let arch = caps
        .cpu_architecture
        .clone()
        .unwrap_or_else(|| std::env::consts::ARCH.to_string());
    let apple_silicon = caps.platform == Platform::MacOS && arch == "aarch64";

    let (acceleration_backend, gpu_name, gpu_vram_gb, unified_memory) = match &caps.gpu {
        Some(gpu) => {
            let backend = match gpu.vendor {
                GPUVendor::Apple => "Metal",
                GPUVendor::Nvidia => "CUDA / Vulkan",
                GPUVendor::AMD => "ROCm / Vulkan",
                GPUVendor::Intel => "Vulkan / SYCL",
                GPUVendor::Unknown => "CPU only",
            };
            (
                backend.to_string(),
                Some(gpu.name.clone()),
                gpu.vram_gb,
                apple_silicon || !gpu.has_dedicated_memory(),
            )
        }
        None => (
            if apple_silicon {
                "Metal".to_string()
            } else {
                "CPU only".to_string()
            },
            None,
            None,
            apple_silicon,
        ),
    };

    build_hardware_diagnostics(HardwareFacts {
        platform: caps.platform.to_string(),
        cpu_architecture: arch,
        cpu_model: caps.cpu_model.clone(),
        cpu_cores: u32::try_from(caps.cpu_cores).unwrap_or(1),
        apple_silicon,
        total_ram_gb: caps.total_ram_gb,
        available_ram_gb: caps
            .available_memory_bytes
            .map(|b| b as f64 / (1024.0 * 1024.0 * 1024.0))
            .unwrap_or(caps.available_ram_gb),
        acceleration_backend,
        gpu_name,
        gpu_vram_gb,
        unified_memory,
        has_gpu: caps.gpu.is_some() || apple_silicon,
    })
}

fn map_sidecar_probe(probe: &SidecarProbeStatus) -> SidecarDiagnostics {
    let status = if !probe.exists || !probe.executable || !probe.usable {
        DiagnosticSeverity::Error
    } else if probe.version.is_none() && probe.actionable_fix.is_some() {
        DiagnosticSeverity::Warning
    } else {
        DiagnosticSeverity::Ok
    };

    SidecarDiagnostics {
        status,
        binary_name: probe.binary_name.clone(),
        resolved_path: probe.resolved_path.display().to_string(),
        exists: probe.exists,
        executable: probe.executable,
        version: probe.version.clone(),
        summary: probe.summary.clone(),
        actionable_fix: probe.actionable_fix.clone(),
    }
}

async fn inspect_chat_model(
    container: &Container,
    settings: &LLMSettingsDto,
    sidecar: &SidecarDiagnostics,
    loaded: &[LoadedInstance],
) -> ModelRuntimeDiagnostics {
    let active_local = container
        .active_models()
        .get_active_chat_model()
        .await
        .ok()
        .flatten()
        .filter(|m| m.location().is_local());

    let local_check = |provider: &str| {
        let model_info = active_local
            .as_ref()
            .map(|m| (m.model_name(), m.model_id(), m.loadable_path()));
        let loaded_match = active_local.as_ref().and_then(|model| {
            loaded
                .iter()
                .find(|inst| matches!(&inst.model, ModelRef::Local { model_id } if model_id == model.model_id()))
                .map(|inst| (inst.context_tokens, inst.degraded.as_deref()))
        });
        evaluate_local_chat(model_info, sidecar, loaded_match, provider)
    };

    match settings.provider {
        LLMProvider::Local => local_check("local"),
        LLMProvider::Llamacpp => inspect_remote_llamacpp(container, settings, loaded).await,
        LLMProvider::Ollama => inspect_remote_ollama(container, settings, loaded).await,
        LLMProvider::Openai => {
            inspect_cloud_chat(container, CloudProvider::Openai, settings, loaded).await
        }
        LLMProvider::Anthropic => {
            inspect_cloud_chat(container, CloudProvider::Anthropic, settings, loaded).await
        }
        LLMProvider::Google => {
            inspect_cloud_chat(container, CloudProvider::Google, settings, loaded).await
        }
        LLMProvider::Auto => {
            if active_local.is_some() {
                local_check("local")
            } else if !settings.llama_cpp.url.trim().is_empty()
                && !settings.llama_cpp.model.trim().is_empty()
            {
                inspect_remote_llamacpp(container, settings, loaded).await
            } else if settings.ollama_configured
                && !settings.ollama_url.trim().is_empty()
                && !settings.model.trim().is_empty()
            {
                inspect_remote_ollama(container, settings, loaded).await
            } else {
                ModelRuntimeDiagnostics {
                    status: DiagnosticSeverity::Unconfigured,
                    provider: "auto".to_string(),
                    model_name: None,
                    model_id: None,
                    endpoint: None,
                    reachable: false,
                    loaded: false,
                    available_models: Vec::new(),
                    summary: "No chat model is configured yet.".to_string(),
                    actionable_fix: Some(
                        "Download a local model in Settings → Models or connect Ollama / llama.cpp in Settings → Chat."
                            .to_string(),
                    ),
                }
            }
        }
    }
}

async fn inspect_remote_llamacpp(
    container: &Container,
    settings: &LLMSettingsDto,
    loaded: &[LoadedInstance],
) -> ModelRuntimeDiagnostics {
    let url = settings.llama_cpp.url.trim().to_string();
    let configured_model = settings.llama_cpp.model.trim().to_string();
    let is_loaded = loaded.iter().any(
        |inst| matches!(&inst.model, ModelRef::LlamaCpp { model } if model == &configured_model),
    );

    if url.is_empty() {
        return remote_error(
            DiagnosticSeverity::Unconfigured,
            "llamacpp",
            &configured_model,
            None,
            false,
            "llama.cpp server URL is not configured.",
            "Enter your llama.cpp server URL in Settings → Chat.",
        );
    }

    let base_url = match settings.llama_cpp.validated_base_url() {
        Ok(base) => base,
        Err(err) => {
            return remote_error(
                DiagnosticSeverity::Error,
                "llamacpp",
                &configured_model,
                Some(url),
                false,
                &format!("Invalid llama.cpp server URL: {err}"),
                "Fix the llama.cpp URL in Settings → Chat (e.g. http://localhost:8080).",
            );
        }
    };

    let header = remote_auth::header(
        container.credentials().as_ref(),
        RemoteServer::LlamaCpp,
        &settings.llama_cpp.auth_header_name,
    )
    .await
    .ok()
    .flatten();

    let client = match crate::features::llm::llama_cpp::remote_client(header) {
        Ok(c) => c,
        Err(err) => {
            return remote_error(
                DiagnosticSeverity::Error,
                "llamacpp",
                &configured_model,
                Some(url),
                false,
                &format!("Could not build HTTP client for llama.cpp: {err}"),
                "Check the llama.cpp authentication header in Settings → Chat.",
            );
        }
    };

    let response = match client
        .get(format!("{base_url}/models"))
        .timeout(REMOTE_PROBE_TIMEOUT)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let reason = if err.is_timeout() {
                "timed out"
            } else if err.is_connect() {
                "connection refused or host unreachable"
            } else {
                "network error"
            };
            return remote_error(
                DiagnosticSeverity::Error,
                "llamacpp",
                &configured_model,
                Some(url.clone()),
                false,
                &format!("Cannot reach llama.cpp server at {url} ({reason})."),
                "Start your llama.cpp server or verify the URL in Settings → Chat, then click Reconnect & Reload.",
            );
        }
    };

    let status_code = response.status();
    if !status_code.is_success() {
        let fix = if status_code.as_u16() == 401 || status_code.as_u16() == 403 {
            "Verify your llama.cpp auth header in Settings → Chat."
        } else {
            "Confirm the URL points to an OpenAI-compatible llama.cpp server."
        };
        return remote_error(
            DiagnosticSeverity::Error,
            "llamacpp",
            &configured_model,
            Some(url.clone()),
            true,
            &format!("llama.cpp server at {url} returned HTTP {status_code}."),
            fix,
        );
    }

    let models: Vec<String> = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|value| {
            value
                .get("data")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("id").and_then(serde_json::Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
        })
        .unwrap_or_default();

    if models.is_empty() {
        return remote_error(
            DiagnosticSeverity::Warning,
            "llamacpp",
            &configured_model,
            Some(url.clone()),
            true,
            &format!("Connected to llama.cpp at {url}, but it reported no loaded models."),
            "Load a model in your llama.cpp server, then click Re-check.",
        );
    }

    if configured_model.is_empty() {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Warning,
            provider: "llamacpp".to_string(),
            model_name: None,
            model_id: None,
            endpoint: Some(url.clone()),
            reachable: true,
            loaded: false,
            available_models: models.clone(),
            summary: format!(
                "Connected to llama.cpp at {url} ({} model(s) available), but no model is selected.",
                models.len()
            ),
            actionable_fix: Some("Select a llama.cpp model in Settings → Chat.".to_string()),
        };
    }

    if !models.iter().any(|m| m == &configured_model) {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Error,
            provider: "llamacpp".to_string(),
            model_name: Some(configured_model.clone()),
            model_id: Some(configured_model.clone()),
            endpoint: Some(url.clone()),
            reachable: true,
            loaded: false,
            available_models: models.clone(),
            summary: format!(
                "Connected to llama.cpp at {url}, but '{configured_model}' is not loaded on the server."
            ),
            actionable_fix: Some(format!(
                "Choose one of the loaded models ({}) in Settings → Chat, or start llama-server with '{configured_model}'.",
                models.join(", ")
            )),
        };
    }

    ModelRuntimeDiagnostics {
        status: DiagnosticSeverity::Ok,
        provider: "llamacpp".to_string(),
        model_name: Some(configured_model.clone()),
        model_id: Some(configured_model),
        endpoint: Some(url.clone()),
        reachable: true,
        loaded: is_loaded,
        available_models: models,
        summary: format!("Connected to llama.cpp at {url} and model is available."),
        actionable_fix: None,
    }
}

async fn inspect_remote_ollama(
    container: &Container,
    settings: &LLMSettingsDto,
    loaded: &[LoadedInstance],
) -> ModelRuntimeDiagnostics {
    let url = settings.ollama_url.trim().trim_end_matches('/').to_string();
    let configured_model = settings.model.trim().to_string();
    let is_loaded = loaded.iter().any(
        |inst| matches!(&inst.model, ModelRef::Ollama { model } if model == &configured_model),
    );

    if url.is_empty() {
        return remote_error(
            DiagnosticSeverity::Unconfigured,
            "ollama",
            &configured_model,
            None,
            false,
            "Ollama server URL is not configured.",
            "Enter your Ollama URL in Settings → Chat.",
        );
    }

    let header = remote_auth::header(
        container.credentials().as_ref(),
        RemoteServer::Ollama,
        &settings.ollama_auth_header_name,
    )
    .await
    .ok()
    .flatten();

    let mut builder = reqwest_client_builder();
    if let Some(h) = header {
        if let Ok(map) = lattice_core::shared::http::auth_header_map(&h.name, &h.value) {
            builder = builder.default_headers(map);
        }
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(err) => {
            return remote_error(
                DiagnosticSeverity::Error,
                "ollama",
                &configured_model,
                Some(url),
                false,
                &format!(
                    "Failed to construct Ollama HTTP client: {}",
                    WithCauses(&err)
                ),
                "Verify Ollama auth settings in Settings → Chat.",
            );
        }
    };

    let response = match client
        .get(format!("{url}/api/tags"))
        .timeout(REMOTE_PROBE_TIMEOUT)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            let reason = if err.is_timeout() {
                "timed out"
            } else if err.is_connect() {
                "connection refused or Ollama not running"
            } else {
                "network error"
            };
            return remote_error(
                DiagnosticSeverity::Error,
                "ollama",
                &configured_model,
                Some(url.clone()),
                false,
                &format!("Cannot reach Ollama server at {url} ({reason})."),
                "Start Ollama (`ollama serve`) or verify the URL in Settings → Chat, then click Reconnect & Reload.",
            );
        }
    };

    let status_code = response.status();
    if !status_code.is_success() {
        return remote_error(
            DiagnosticSeverity::Error,
            "ollama",
            &configured_model,
            Some(url.clone()),
            true,
            &format!("Ollama at {url} returned HTTP {status_code} on /api/tags."),
            "Verify Ollama URL and authentication in Settings → Chat. For a llama.cpp server, choose the llama.cpp provider.",
        );
    }

    let models: Vec<String> = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|value| {
            value
                .get("models")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("name").and_then(serde_json::Value::as_str))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
        })
        .unwrap_or_default();

    if models.is_empty() {
        return remote_error(
            DiagnosticSeverity::Warning,
            "ollama",
            &configured_model,
            Some(url.clone()),
            true,
            &format!("Connected to Ollama at {url}, but no models are pulled yet."),
            "Pull a model with `ollama pull <model>`, then click Re-check.",
        );
    }

    if configured_model.is_empty() {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Warning,
            provider: "ollama".to_string(),
            model_name: None,
            model_id: None,
            endpoint: Some(url.clone()),
            reachable: true,
            loaded: false,
            available_models: models.clone(),
            summary: format!(
                "Connected to Ollama at {url} ({} model(s) installed), but no chat model is selected.",
                models.len()
            ),
            actionable_fix: Some("Choose an Ollama model in Settings → Chat.".to_string()),
        };
    }

    if !ollama_model_matches(&models, &configured_model) {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Error,
            provider: "ollama".to_string(),
            model_name: Some(configured_model.clone()),
            model_id: Some(configured_model.clone()),
            endpoint: Some(url.clone()),
            reachable: true,
            loaded: false,
            available_models: models,
            summary: format!(
                "Ollama is reachable at {url}, but '{configured_model}' is not installed."
            ),
            actionable_fix: Some(format!(
                "Run `ollama pull {configured_model}` or choose an installed model in Settings → Chat."
            )),
        };
    }

    ModelRuntimeDiagnostics {
        status: DiagnosticSeverity::Ok,
        provider: "ollama".to_string(),
        model_name: Some(configured_model.clone()),
        model_id: Some(configured_model.clone()),
        endpoint: Some(url.clone()),
        reachable: true,
        loaded: is_loaded,
        available_models: models,
        summary: format!("Connected to Ollama at {url} and '{configured_model}' is available."),
        actionable_fix: None,
    }
}

fn remote_error(
    status: DiagnosticSeverity,
    provider: &str,
    configured_model: &str,
    endpoint: Option<String>,
    reachable: bool,
    summary: &str,
    fix: &str,
) -> ModelRuntimeDiagnostics {
    ModelRuntimeDiagnostics {
        status,
        provider: provider.to_string(),
        model_name: (!configured_model.is_empty()).then(|| configured_model.to_string()),
        model_id: None,
        endpoint,
        reachable,
        loaded: false,
        available_models: Vec::new(),
        summary: summary.to_string(),
        actionable_fix: Some(fix.to_string()),
    }
}

async fn inspect_cloud_chat(
    container: &Container,
    provider: CloudProvider,
    settings: &LLMSettingsDto,
    loaded: &[LoadedInstance],
) -> ModelRuntimeDiagnostics {
    let id = cloud_provider_id(provider);
    let label = cloud_provider_name(provider);
    let configured_model = settings.model.trim().to_string();
    let has_key = cloud_api_key(container.credentials().as_ref(), id)
        .await
        .ok()
        .flatten()
        .is_some();
    let is_loaded = loaded.iter().any(|inst| {
        matches!(&inst.model, ModelRef::Cloud { provider: p, model } if *p == provider && model == &configured_model)
    });

    if !has_key {
        return remote_error(
            DiagnosticSeverity::Error,
            id,
            &configured_model,
            None,
            false,
            &format!("No {label} API key is saved."),
            &format!("Add your {label} API key in Settings → Chat."),
        );
    }

    if configured_model.is_empty() {
        return remote_error(
            DiagnosticSeverity::Warning,
            id,
            "",
            None,
            true,
            &format!("{label} API key is saved, but no model is selected."),
            &format!("Choose a {label} model in Settings → Chat."),
        );
    }

    ModelRuntimeDiagnostics {
        status: DiagnosticSeverity::Ok,
        provider: id.to_string(),
        model_name: Some(configured_model.clone()),
        model_id: Some(configured_model),
        endpoint: None,
        reachable: true,
        loaded: is_loaded,
        available_models: Vec::new(),
        summary: format!("{label} API key saved and model configured."),
        actionable_fix: None,
    }
}

async fn inspect_embedding_and_index(
    container: &Container,
    sidecar: &SidecarDiagnostics,
) -> (EmbeddingRuntimeDiagnostics, VectorIndexDiagnostics) {
    let active_embed = container
        .active_models()
        .get_active_embedding_model()
        .await
        .ok()
        .flatten();
    let loaded_port = container.embedding_runtime.current_model();
    let runtime_index = container.search.runtime_index();
    let bound_identity = runtime_index.identity();
    let is_bound = runtime_index.is_bound();
    let index_dimension = u32::try_from(runtime_index.dimension()).unwrap_or(0);
    let indexed_vectors = u64::try_from(runtime_index.count()).unwrap_or(0);
    let compression = describe_compression(&runtime_index.compression());
    let total_chunks =
        crate::infrastructure::persistence::repositories::embedding::generation::count_chunks_with_content(
            container.database(),
        )
        .await
        .ok()
        .and_then(|c| u64::try_from(c).ok())
        .unwrap_or(0);

    let (embedding_diag, model_dimension) = match active_embed {
        None => (
            EmbeddingRuntimeDiagnostics {
                status: DiagnosticSeverity::Unconfigured,
                model_name: None,
                model_id: None,
                loaded: false,
                model_dimension: None,
                summary: "No active embedding model is configured.".to_string(),
                actionable_fix: Some(
                    "Download and activate an embedding model in Settings → Models / Downloaded to enable semantic search."
                        .to_string(),
                ),
            },
            None,
        ),
        Some(model) => {
            let model_name = model.model_name().to_string();
            let model_id = model.model_id().to_string();

            if sidecar.status == DiagnosticSeverity::Error {
                (
                    EmbeddingRuntimeDiagnostics {
                        status: DiagnosticSeverity::Error,
                        model_name: Some(model_name.clone()),
                        model_id: Some(model_id),
                        loaded: false,
                        model_dimension: None,
                        summary: format!(
                            "Cannot start embedding model '{model_name}': the bundled llama-server sidecar is unavailable."
                        ),
                        actionable_fix: sidecar.actionable_fix.clone(),
                    },
                    None,
                )
            } else if let Some(port) = loaded_port.as_ref() {
                if let Some(failure) = port.load_failure() {
                    (
                        EmbeddingRuntimeDiagnostics {
                            status: DiagnosticSeverity::Error,
                            model_name: Some(model_name.clone()),
                            model_id: Some(model_id),
                            loaded: false,
                            model_dimension: None,
                            summary: format!(
                                "Embedding model '{model_name}' failed to load: {failure}"
                            ),
                            actionable_fix: Some(
                                "Click Reconnect & Reload to retry loading the embedding model."
                                    .to_string(),
                            ),
                        },
                        None,
                    )
                } else {
                    let dim = u32::try_from(port.dimension()).ok();
                    (
                        EmbeddingRuntimeDiagnostics {
                            status: DiagnosticSeverity::Ok,
                            model_name: Some(model_name),
                            model_id: Some(model_id),
                            loaded: true,
                            model_dimension: dim,
                            summary: format!("Loaded and ready ({} dimensions).", port.dimension()),
                            actionable_fix: None,
                        },
                        dim,
                    )
                }
            } else {
                let gguf_path = match model.location() {
                    ModelLocation::LocalFile { path } => Some(path.as_path()),
                    _ => None,
                };
                match gguf_path {
                    Some(path) if !path.is_file() => (
                        EmbeddingRuntimeDiagnostics {
                            status: DiagnosticSeverity::Error,
                            model_name: Some(model_name.clone()),
                            model_id: Some(model_id),
                            loaded: false,
                            model_dimension: None,
                            summary: format!(
                                "Embedding model '{model_name}' file is missing on disk ({}).",
                                path.display()
                            ),
                            actionable_fix: Some(
                                "Re-download the embedding model in Settings → Models or activate another one."
                                    .to_string(),
                            ),
                        },
                        None,
                    ),
                    Some(path) => {
                        let header_dim = container
                            .embedding_starter
                            .header(path)
                            .await
                            .and_then(|h| h.dimension);
                        (
                            EmbeddingRuntimeDiagnostics {
                                status: DiagnosticSeverity::Ok,
                                model_name: Some(model_name),
                                model_id: Some(model_id),
                                loaded: false,
                                model_dimension: header_dim,
                                summary: match header_dim {
                                    Some(dim) => format!(
                                        "Ready on disk ({dim} dimensions; loads automatically on first search or via Reconnect & Reload)."
                                    ),
                                    None => "Configured on disk (loads automatically on first search or via Reconnect & Reload)."
                                        .to_string(),
                                },
                                actionable_fix: None,
                            },
                            header_dim,
                        )
                    }
                    None => (
                        EmbeddingRuntimeDiagnostics {
                            status: DiagnosticSeverity::Error,
                            model_name: Some(model_name.clone()),
                            model_id: Some(model_id),
                            loaded: false,
                            model_dimension: None,
                            summary: format!(
                                "Embedding model '{model_name}' is not a local GGUF file."
                            ),
                            actionable_fix: Some(
                                "Select a downloaded GGUF embedding model in Settings → Downloaded."
                                    .to_string(),
                            ),
                        },
                        None,
                    ),
                }
            }
        }
    };

    let vector_diag = evaluate_vector_index(
        is_bound,
        bound_identity,
        index_dimension,
        model_dimension,
        indexed_vectors,
        total_chunks,
        compression,
        embedding_diag.status == DiagnosticSeverity::Unconfigured,
    );

    (embedding_diag, vector_diag)
}
