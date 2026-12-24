//! LLM factory: a local GGUF behind the bundled llama-server, or an Ollama
//! endpoint, each behind its backend's scheduler.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

use crate::features::llm::engine::gguf_metadata::GgufModelInfo;
#[cfg(test)]
use crate::features::llm::engine::models::{ModelFamily, Quantization};
use crate::features::llm::engine::sidecar_manager::{
    memory_hint, SidecarConfig, SidecarHandle, SpeculativeDecoding,
};
use crate::features::llm::engine::system::{BackendDevices, GPUInfo, SystemCapabilities};
use crate::features::llm::engine::types::LLMError;
use crate::features::llm::engine::vision::local_vision;
#[cfg(test)]
use crate::features::llm::engine::ModelInfo;
use crate::features::llm::engine::{GenerationConfig, OllamaClient};
use crate::features::llm::scheduler::SchedulerRegistry;
use lattice_core::application::contracts::settings::{
    LLMSettingsDto, ModelWindowDto, SpeculativeDecodingDto,
};
use lattice_core::application::ports::llm_port::RemoteHeader;
use lattice_core::application::ports::LLMPort;
use lattice_core::domain::models::fit::ServerBuffers;
use lattice_core::domain::models::selection::ModelFormat;
use lattice_core::shared::error::AppError;

/// Configuration for LLM client creation.
///
/// Supports multiple backend types with specific configuration for each.
#[derive(Debug, Clone)]
pub enum LLMConfig {
    /// Local LLM routed through the bundled `llama-server` sidecar. Requires
    /// `app_handle` to be supplied so the sidecar is registered for the
    /// shutdown sweep.
    Local {
        /// Path to GGUF model file
        model_path: PathBuf,
        /// Number of GPU layers to offload (-1 = all, 0 = CPU only, 1-N = specific layers)
        n_gpu_layers: i32,
        /// Generation configuration (temperature, top-p, etc.)
        generation_config: GenerationConfig,
        /// Tauri AppHandle, through which the llama-server child is
        /// registered for the shutdown sweep. Populated by the DI
        /// Container via `with_app_handle()` at app boot. `None` is
        /// only acceptable in test fixtures that don't reach the
        /// sidecar dispatch path.
        app_handle: Option<tauri::AppHandle>,
        /// How the user asked the bundled server to run.
        server: LocalServerOptions,
    },
    /// Ollama HTTP API
    Ollama {
        /// Ollama server endpoint (e.g., "http://localhost:11434")
        endpoint: String,
        /// Model name (e.g., "llama3.1:8b", "mistral")
        model: String,
        /// Optional auth header to include with requests
        auth_header: Option<RemoteHeader>,
        /// Generation configuration (temperature, top-p, etc.)
        generation_config: GenerationConfig,
    },
}

/// How the user asked a bundled server to run, as opposed to which model it
/// runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct LocalServerOptions {
    /// The context window the user saved, for this model or for every local
    /// one. `None` launches the model at the window it was trained for.
    pub context_window: Option<u32>,
    /// Speculative decoding the user opted into; it reaches the server only
    /// for a model that can draft.
    pub speculative_decoding: SpeculativeDecoding,
    /// Explicit `--parallel` (`-np`) slot count from per-model settings.
    pub parallel_slots: Option<u32>,
    /// Explicit RNG seed (`-s`) from per-model settings.
    pub seed: Option<u32>,
    /// Whether to quantize the KV cache (`-ctk q8_0 -ctv q8_0`).
    pub kv_cache_quantization: bool,
    /// The user lets this model see: on unless switched off for it, and it
    /// reaches the server only when the catalog's projector is downloaded.
    pub vision: bool,
    /// Whether that projector was on disk when the server was asked for. Not
    /// a setting: it tells a server started before the download finished
    /// from one started after, so the next request gets one that sees.
    pub projector_ready: bool,
}

impl LocalServerOptions {
    pub fn from_settings(settings: &LLMSettingsDto) -> Self {
        Self {
            context_window: settings.local_context_window,
            speculative_decoding: match settings.speculative_decoding {
                SpeculativeDecodingDto::Off => SpeculativeDecoding::Off,
                SpeculativeDecodingDto::MtpDraft { n_max } => {
                    SpeculativeDecoding::MtpDraft { n_max }
                }
            },
            parallel_slots: None,
            seed: None,
            kv_cache_quantization: false,
            vision: true,
            projector_ready: false,
        }
    }

    /// Apply any saved per-model configuration for `model_id`.
    pub fn with_model_config(
        mut self,
        model_config: Option<&lattice_core::application::contracts::settings::LocalModelConfigDto>,
    ) -> Self {
        if let Some(cfg) = model_config {
            if cfg.context_length.is_some() {
                self.context_window = cfg.context_length;
            }
            self.parallel_slots = cfg.max_concurrent_predictions;
            self.seed = cfg.seed;
            self.kv_cache_quantization = cfg.kv_cache_quantization;
            self.vision = cfg.vision != Some(false);
        }
        self
    }
}

/// Creates the LLM client `config` describes, behind the app's `schedulers`,
/// with the bundled server it runs on for a local model.
///
/// # Errors
///
/// - `LLMError::ModelNotFound` if local model file doesn't exist
/// - `LLMError::ClientUnavailable` if Ollama service is unreachable
/// - `LLMError::LoadFailed` if model fails to load
pub(crate) async fn create_llm(
    config: LLMConfig,
    schedulers: &SchedulerRegistry,
    devices: &BackendDevices,
) -> std::result::Result<CreatedLlm, LLMError> {
    match config {
        LLMConfig::Local {
            model_path,
            n_gpu_layers,
            generation_config,
            app_handle,
            server,
        } => {
            // The Tauri AppHandle is populated through
            // Container::with_app_handle.
            let app = app_handle.ok_or_else(|| {
                LLMError::InvalidConfig(
                    "LLMConfig::Local.app_handle is None — Container must be constructed with \
                     `.with_app_handle(handle)` so the sidecar process can be spawned"
                        .to_string(),
                )
            })?;
            create_local_llm_sidecar(
                &app,
                &model_path,
                n_gpu_layers,
                generation_config,
                server,
                schedulers,
                devices,
            )
            .await
        }
        LLMConfig::Ollama {
            endpoint,
            model,
            auth_header,
            generation_config,
        } => {
            // A bare configuration carries no Settings to read a vision
            // declaration from, so this client cannot see.
            let llm = create_ollama_llm(
                &endpoint,
                &model,
                auth_header,
                generation_config,
                None,
                None,
                schedulers,
            )
            .await?;
            Ok(CreatedLlm { llm, server: None })
        }
    }
}

/// A model client, and the bundled server it runs on when Lattice runs one.
pub(crate) struct CreatedLlm {
    pub(crate) llm: Arc<dyn LLMPort>,
    pub(crate) server: Option<ServerFacts>,
}

/// How a bundled server actually came up, which can differ from what was asked
/// for: the sidecar falls back to the CPU when the GPU will not start it.
#[derive(Clone)]
pub(crate) struct ServerFacts {
    /// The window, in tokens, it was launched with.
    pub(crate) context_size: u32,
    /// Layers offloaded to the GPU; 0 runs on the CPU.
    pub(crate) n_gpu_layers: u32,
    /// Buffer sizing used for GPU memory accounting (KV quantization, slot
    /// count, and `for_dedicated_gpu()` on discrete cards), matching
    /// `SidecarRegistry::gpu_bytes_where` and `config::hint_for`.
    pub(crate) buffers: ServerBuffers,
    /// How it differs from the configuration asked for, when it does.
    pub(crate) degraded: Option<String>,
    /// The live sidecar handle when backed by a real process, so eviction can
    /// await its OS exit and VRAM release before spawning a replacement.
    pub(crate) sidecar: Option<Arc<SidecarHandle>>,
}

impl std::fmt::Debug for ServerFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerFacts")
            .field("context_size", &self.context_size)
            .field("n_gpu_layers", &self.n_gpu_layers)
            .field("buffers", &self.buffers)
            .field("degraded", &self.degraded)
            .field("has_sidecar", &self.sidecar.is_some())
            .finish()
    }
}

/// Creates a local-LLM client on the bundled `llama-server` sidecar: starts
/// the child process (Metal on macOS, Vulkan on Windows/Linux, else CPU),
/// waits for readiness, and puts a `LlamaCppLlm` that owns the handle behind
/// the server's scheduler. A role whose model is already running gets a
/// client over that server (see `SidecarManager::start_shared`).
async fn create_local_llm_sidecar(
    app: &tauri::AppHandle,
    model_path: &Path,
    n_gpu_layers: i32,
    generation_config: GenerationConfig,
    server: LocalServerOptions,
    schedulers: &SchedulerRegistry,
    devices: &BackendDevices,
) -> std::result::Result<CreatedLlm, LLMError> {
    use crate::features::llm::engine::sidecar_manager::{SidecarManager, SidecarRegistry};
    use crate::features::llm::engine::system::detect_capabilities_with_app;
    use tauri::Manager;

    info!(
        "Creating local LLM (sidecar) from: {}",
        model_path.display()
    );

    if !model_path.exists() {
        return Err(LLMError::Other(format!(
            "Model file not found: {}",
            model_path.display()
        )));
    }

    let format = detect_model_format(model_path);
    if format == ModelFormat::Safetensors {
        return Err(LLMError::InvalidConfig(format!(
            "Safetensors chat models are not supported by the bundled llama-server sidecar. \
             Download the GGUF version of this model instead. (Path: {})",
            model_path.display()
        )));
    }

    let capabilities = detect_capabilities_with_app(app, devices).await;
    tracing::info!(
        "Detected system capabilities for sidecar: {}",
        capabilities.summary()
    );

    // Leave room for servers other models already hold on the GPU.
    let registry = app.try_state::<SidecarRegistry>();
    let other_models_bytes = registry.as_ref().map_or(0, |registry| {
        registry.other_models_gpu_bytes(model_path, &capabilities)
    });
    let gguf_info = crate::features::llm::engine::gguf_metadata::read_model_info(model_path);
    let Some(config) = starting_config(
        model_path,
        n_gpu_layers,
        server,
        &capabilities,
        gguf_info.as_ref(),
        other_models_bytes,
    ) else {
        return Err(no_trained_length(model_path));
    };
    // The server already running for this model is shared, whatever window
    // it was fitted to while the memory was free.
    let config = registry
        .as_ref()
        .and_then(|registry| registry.running_alike(&config))
        .unwrap_or(config);
    let window = config.context_size;
    if let Some(trained) = gguf_info
        .as_ref()
        .and_then(|info| info.trained_context_length)
        .filter(|trained| window > *trained)
    {
        tracing::warn!(
            window,
            trained,
            "Configured context window exceeds what this model was trained for; \
             llama.cpp will extend it by rope scaling, which costs quality"
        );
    }

    // A saved window is the user's: said, never changed.
    let hint = memory_hint(
        &config,
        &capabilities,
        other_models_bytes,
        gguf_info.as_ref(),
    );
    if let Some(hint) = hint.filter(|hint| !hint.fits()) {
        warn!(
            window = config.context_size,
            needed_bytes = hint.needed.total(),
            spare_bytes = hint.room.spare(),
            fits_window = ?hint.fits_window,
            "The chosen context window may not fit in this machine's memory; starting it anyway"
        );
    }
    let dedicated_gpu = capabilities
        .gpu
        .as_ref()
        .is_some_and(GPUInfo::has_dedicated_memory);
    let buffers = if dedicated_gpu {
        config.buffers().for_dedicated_gpu()
    } else {
        config.buffers()
    };

    // The server sees only when it was started with the projector.
    let vision = config
        .projector_path
        .as_ref()
        .and_then(|_| local_vision(model_path, server.vision))
        .map(|(_, geometry)| geometry);
    let handle = SidecarManager::start_shared(app, config)
        .await
        .map_err(|error| with_memory_hint(error, hint))?;
    let binary = handle.binary().label();
    let facts = ServerFacts {
        context_size: handle.context_size(),
        n_gpu_layers: handle.n_gpu_layers(),
        buffers,
        degraded: handle.degraded().map(|degraded| match hint {
            Some(hint) => format!("{degraded}. {}", hint.describe()),
            None => degraded.to_owned(),
        }),
        sidecar: Some(Arc::clone(&handle)),
    };
    if let Some(degraded) = &facts.degraded {
        // The user asked for one configuration and got another: the CPU
        // instead of the GPU. Never silent.
        warn!(
            binary,
            n_gpu_layers = facts.n_gpu_layers,
            context_size = facts.context_size,
            "Local LLM started in a degraded configuration: {degraded}"
        );
    }
    let model_name = model_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("local")
        .to_string();

    let supports_tools = crate::features::llm::engine::gguf_metadata::file_supports_tool_calling(
        model_path,
        gguf_info.as_ref(),
    );
    let supports_thinking = crate::features::llm::engine::gguf_metadata::file_supports_thinking(
        model_path,
        gguf_info.as_ref(),
    );

    let model_thinking = crate::features::llm::engine::thinking_policy::thinking_policy_for_info(
        model_path,
        gguf_info.as_ref(),
    );
    let llm = crate::features::llm::llama_cpp::LlamaCppLlm::sidecar(
        handle,
        model_name,
        generation_config,
        supports_tools,
        supports_thinking,
        model_thinking,
        vision,
    )
    .map_err(|e| LLMError::Other(e.to_string()))?;
    info!(
        binary,
        n_gpu_layers = facts.n_gpu_layers,
        supports_tools,
        supports_thinking,
        ?model_thinking,
        "Local LLM (sidecar) ready"
    );
    Ok(CreatedLlm {
        llm: llm.schedule(schedulers).await,
        server: Some(facts),
    })
}

/// The refusal for a model whose header does not say what window it was
/// trained for, when the user has saved none.
fn no_trained_length(model_path: &Path) -> LLMError {
    LLMError::InvalidConfig(format!(
        "{} does not say in its header how long a context it was trained for. Set its \
         context length in Settings → Models & AI → Models & Roles.",
        model_path.display()
    ))
}

/// The window a bundled server of a model is launched with before the
/// machine's memory is considered: the one the user saved, else the one the
/// model's header, `gguf_info`, says it was trained for. `None` when neither
/// is known.
pub(crate) fn launch_window(
    server: LocalServerOptions,
    gguf_info: Option<&GgufModelInfo>,
) -> Option<u32> {
    server
        .context_window
        .filter(|window| *window > 0)
        .or_else(|| gguf_info.and_then(|info| info.trained_context_length))
}

/// The server `model_path` is started as, window included. A window the user
/// saved is used as it is. With none saved, the window is the largest the
/// memory hint says fits beside `other_models_bytes` held on the GPU, up to
/// the trained length; where the hint cannot say, or not even the weights
/// fit, it is the trained length. A GPU server also carries the window its
/// CPU attempt is fitted to in system RAM. `None` when no window is known.
///
/// Admission prices a server with this before it is started, so it must
/// arrive at exactly the configuration the start does.
pub(crate) fn starting_config(
    model_path: &Path,
    n_gpu_layers: i32,
    server: LocalServerOptions,
    capabilities: &SystemCapabilities,
    gguf_info: Option<&GgufModelInfo>,
    other_models_bytes: u64,
) -> Option<SidecarConfig> {
    let window = launch_window(server, gguf_info)?;
    let mut config = sidecar_config(
        model_path,
        n_gpu_layers,
        window,
        server,
        capabilities,
        gguf_info,
    );
    if server.context_window.is_some_and(|saved| saved > 0) {
        return Some(config);
    }
    config.auto_window = true;
    let fitted_below_trained = |config: &SidecarConfig, held: u64| {
        memory_hint(config, capabilities, held, gguf_info)
            .and_then(|hint| hint.fits_window)
            .filter(|fits| (1..window).contains(fits))
    };
    if let Some(fits) = fitted_below_trained(&config, other_models_bytes) {
        config.context_size = fits;
    }
    if config.n_gpu_layers > 0 {
        let cpu = fitted_below_trained(&config.without_gpu_offload(), 0).unwrap_or(window);
        config.cpu_context_size = (cpu != config.context_size).then_some(cpu);
    }
    Some(config)
}

/// The server `model_path` is started as: `window` tokens, offloaded as
/// `capabilities` allow, shaped by `server`, what the user asked for. A
/// non-negative `n_gpu_layers` overrides the detected offload; `gguf_info` is
/// the file's header.
///
/// Admission prices a server with this before it is started, so it must
/// arrive at exactly the configuration the start does.
pub(crate) fn sidecar_config(
    model_path: &Path,
    n_gpu_layers: i32,
    window: u32,
    server: LocalServerOptions,
    capabilities: &SystemCapabilities,
    gguf_info: Option<&GgufModelInfo>,
) -> SidecarConfig {
    let mut config =
        SidecarConfig::from_capabilities(model_path.to_path_buf(), capabilities, window);
    config.kv_cache_quantization = server.kv_cache_quantization;
    config.parallel_slots = server.parallel_slots;
    config.seed = server.seed;
    // The catalog's projector, once downloaded and unless switched off. MTP
    // drafting is kept beside it: the pinned server drafts and sees at once.
    config.projector_path = local_vision(model_path, server.vision).map(|(projector, _)| projector);

    // Whether this GGUF can draft comes from the catalog or the GGUF header's
    // `nextn_predict_layers`; the user's choice only applies to a model that can.
    config.mtp_capable =
        lattice_core::domain::models::curated::chat_model_uses_mtp_draft(model_path)
            || gguf_info
                .and_then(|info| info.shape.nextn_predict_layers)
                .is_some_and(|layers| layers > 0);
    config.speculative_decoding = server.speculative_decoding;

    if n_gpu_layers >= 0 {
        let override_ngl = u32::try_from(n_gpu_layers)
            .unwrap_or(crate::features::llm::engine::sidecar_manager::ALL_GPU_LAYERS);
        if override_ngl != config.n_gpu_layers {
            tracing::info!(
                "Caller-supplied n_gpu_layers ({}) overrides detected ({})",
                override_ngl,
                config.n_gpu_layers
            );
            config.n_gpu_layers = override_ngl;
        }
    }
    config
}

/// A start that failed, with what the memory hint knew about it beside
/// llama-server's own error, so the user can see whether the window they
/// chose was more than the machine has. An error that names a broken install
/// or an unreadable file is about neither, and is left as it is.
fn with_memory_hint(
    error: LLMError,
    hint: Option<crate::features::llm::engine::sidecar_manager::MemoryHint>,
) -> LLMError {
    let Some(hint) = hint else {
        return error;
    };
    match error {
        LLMError::SidecarBinaryUnusable(_) | LLMError::ModelUnsupported(_) => error,
        LLMError::Other(message) => LLMError::Other(format!("{message}\n\n{}", hint.describe())),
        error => LLMError::Other(format!("{error}\n\n{}", hint.describe())),
    }
}

/// What the Ollama server in `settings` reports for `model`, reached with
/// `auth_header` (see `remote_auth::header`). It reports a window only: an
/// output ceiling is not something it limits.
pub(crate) async fn reported_ollama_window(
    settings: &LLMSettingsDto,
    auth_header: Option<RemoteHeader>,
    model: &str,
) -> lattice_core::shared::error::Result<ModelWindowDto> {
    let client = OllamaClient::with_model_and_timeouts_and_header(
        settings.ollama_url.trim(),
        model,
        Duration::from_secs(8),
        Duration::from_secs(8),
        auth_header,
    )?;
    Ok(ModelWindowDto {
        context_window: client
            .reported_window()
            .await
            .and_then(|window| u32::try_from(window).ok()),
        max_output_tokens: None,
    })
}

/// Create an Ollama LLM client, run at `context_window` (the settings'
/// window, when there are settings) held to what the server reports for the
/// model.
pub(crate) async fn create_ollama_llm(
    endpoint: &str,
    model: &str,
    auth_header: Option<RemoteHeader>,
    generation_config: GenerationConfig,
    vision: Option<lattice_core::domain::models::vision::VisionGeometry>,
    context_window: Option<u32>,
    schedulers: &SchedulerRegistry,
) -> std::result::Result<Arc<dyn LLMPort>, LLMError> {
    info!("Creating Ollama LLM client: {} @ {}", model, endpoint);

    let client = OllamaClient::with_model_and_timeouts_and_header(
        endpoint,
        model,
        Duration::from_secs(120),
        Duration::from_secs(300),
        auth_header,
    )
    .map_err(|e| {
        error!("Failed to create Ollama client: {}", e);
        match e {
            AppError::InvalidInput(msg) => LLMError::InvalidConfig(msg),
            AppError::Network(msg) => LLMError::Network(msg),
            _ => LLMError::ClientUnavailable(e.to_string()),
        }
    })?;

    let client = client
        .with_generation_config(generation_config)
        .with_vision(vision);

    // A server that cannot be connected to is an outage and stays one, so
    // the caller can wait for it rather than give up on the work.
    client.reach().await.map_err(|e| {
        error!("Ollama health check failed: {}: {}", endpoint, e);
        match e {
            AppError::Network(msg) => LLMError::Network(msg),
            _ => LLMError::ClientUnavailable(e.to_string()),
        }
    })?;
    let window = client
        .resolve_context_window(context_window.and_then(|w| usize::try_from(w).ok()))
        .await;
    info!(window, "Ollama context window");
    let client = client.with_context_window(window);

    info!("Ollama LLM client created successfully");
    Ok(client.schedule(schedulers))
}

/// Infer model information from file path.
///
/// This is a simple heuristic that extracts model metadata from the filename.
/// For production use, consider storing model metadata separately.
#[cfg(test)]
fn infer_model_info(path: &Path) -> ModelInfo {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown");

    let lowercase_filename = filename.to_ascii_lowercase();
    let has_token = |needle: &str| {
        lowercase_filename
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token == needle)
    };

    let family = if has_token("llama") {
        ModelFamily::Llama
    } else if has_token("mistral") || has_token("mixtral") {
        ModelFamily::Mistral
    } else if has_token("gemma") {
        ModelFamily::Gemma
    } else if has_token("phi") {
        ModelFamily::Phi
    } else {
        ModelFamily::Other
    };

    let quantization = if filename.contains("Q4") || filename.contains("q4") {
        Some(Quantization::Q4)
    } else if filename.contains("Q5") || filename.contains("q5") {
        Some(Quantization::Q5)
    } else if filename.contains("Q8") || filename.contains("q8") {
        Some(Quantization::Q8)
    } else if filename.contains("F16") || filename.contains("f16") {
        Some(Quantization::F16)
    } else if filename.contains("F32") || filename.contains("f32") {
        Some(Quantization::F32)
    } else {
        None
    };

    // Detect on-disk format. A directory with config.json + safetensors
    // shards is the HF safetensors layout; anything else is treated as
    // GGUF (single-file blob).
    let format = detect_model_format(path);

    // Estimate size. For GGUF, the file size; for safetensors, walk the
    // directory and sum every .safetensors shard. Defaults to 4 GB if
    // neither path resolves cleanly.
    let size_mb = match format {
        ModelFormat::Gguf => std::fs::metadata(path)
            .map(|m| m.len() / 1_048_576)
            .unwrap_or(4000),
        ModelFormat::Safetensors => sum_safetensors_dir_size_mb(path).unwrap_or(8000),
    };

    ModelInfo {
        name: filename.to_string(),
        family,
        quantization,
        size_mb,
        format,
    }
}

/// Whether a model path on disk is GGUF or safetensors: a `.gguf` file is
/// GGUF, a directory with `config.json` and a `*.safetensors` shard is
/// safetensors, and anything else is GGUF, for the loader to reject cleanly.
pub fn detect_model_format(path: &Path) -> ModelFormat {
    if path.is_file() {
        let lower = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if lower.as_deref() == Some("gguf") {
            return ModelFormat::Gguf;
        }
        // Files that aren't .gguf fall through to GGUF default; the
        // loader's pre-flight magic-bytes check will reject anything
        // that isn't actually GGUF with a clean error.
        return ModelFormat::Gguf;
    }

    if path.is_dir() {
        let has_config = path.join("config.json").is_file();
        let has_safetensors = std::fs::read_dir(path)
            .map(|entries| {
                entries.flatten().any(|e| {
                    e.path()
                        .extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|x| x.eq_ignore_ascii_case("safetensors"))
                })
            })
            .unwrap_or(false);
        if has_config && has_safetensors {
            return ModelFormat::Safetensors;
        }
    }

    ModelFormat::Gguf
}

/// Sum the size of every `.safetensors` shard in a HF model directory.
/// Returns size in MiB. Used for the memory pre-flight check before
/// loading. Errors during traversal collapse to `None` so the caller
/// can fall back to a conservative default.
#[cfg(test)]
fn sum_safetensors_dir_size_mb(dir: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_shard = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"));
        if is_shard {
            if let Ok(meta) = std::fs::metadata(&path) {
                total = total.saturating_add(meta.len());
            }
        }
    }
    if total == 0 {
        None
    } else {
        Some(total / 1_048_576)
    }
}

/// Map low-level model load failures to user-friendly compatibility messages.
#[cfg(test)]
fn map_local_model_load_error(error: LLMError, model_path: &Path) -> LLMError {
    let error_message = error.to_string();

    if error_message.contains("Cannot find tensor info for") {
        let model_name = model_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("selected model");

        return LLMError::Other(format!(
            "Model '{}' is incompatible with the current GGUF loader (missing tensor metadata). \
             This GGUF variant likely uses tensor names/layout unsupported by this build. \
             Try a different GGUF for this model family or update to a newer llama-server build. \
             Original error: {}",
            model_name, error_message
        ));
    }

    error
}

#[cfg(test)]
mod mock;

#[cfg(test)]
pub use mock::MockLLMPort;

/// The first GGUF model file found in the standard directories.
pub fn find_local_model() -> Option<PathBuf> {
    let mut search_paths = vec![PathBuf::from("models"), PathBuf::from("../models")];

    if let Some(data_dir) = std::env::var_os("XDG_DATA_HOME")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
    {
        search_paths.push(data_dir.join("lattice/models"));
    }

    for search_path in search_paths {
        if let Ok(entries) = std::fs::read_dir(&search_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("gguf") {
                    info!("Found local model: {}", path.display());
                    return Some(path);
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests;
