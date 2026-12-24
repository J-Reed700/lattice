//! What a new bundled server asks of the GPU memory the others leave.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;

use crate::llm::engine::factory::{starting_config, LocalServerOptions};
use crate::llm::engine::gguf_metadata::{read_model_info, GgufModelInfo};
use crate::llm::engine::sidecar_manager::{
    memory_hint, Admission, SidecarConfig, SidecarRegistry, SidecarRuntime,
};
use crate::llm::engine::system::{
    detect_capabilities_with_sidecar, BackendDevices, SystemCapabilities,
};
use crate::llm::loading::LlmRuntime;

/// A bundled server outside the pool of loaded LLMs that admission may stop
/// to make room, while it is idle: the embedding and reranking servers. Each
/// is started again by the next request that needs it.
#[async_trait]
pub trait IdleServer: Send + Sync {
    /// What the logs call it.
    fn name(&self) -> String;
    /// The GPU memory stopping it would free, while it runs on the GPU with
    /// nothing in flight; `None` while it is busy, stopped, or on the CPU.
    fn idle_gpu_bytes(&self) -> Option<u64>;
    /// Stop it, and return once its process has exited: its GPU memory is
    /// only free for the next server then.
    async fn stop(&self);
}

/// What starting a bundled server would ask of the machine's memory. Only a
/// hint: no load is ever refused on it, and a window the user saved is never
/// changed to fit.
#[async_trait]
pub trait GpuBudget: Send + Sync {
    /// Whether a server for `path` launched with `launch` fits now. It only
    /// decides whether idle models are unloaded to make room.
    async fn admission(&self, path: &Path, launch: LocalServerOptions) -> Admission;

    /// Whether a server started for `config` fits now: what [`Self::admission`]
    /// answers, for a server whose configuration is already decided, such as
    /// the embedding server.
    async fn server_admission(&self, config: &SidecarConfig) -> Admission;

    /// The largest windows, up to the one it was trained for, at which `path`
    /// fits this machine's memory beside the models loaded now, with its KV
    /// cache at f16 and quantized.
    async fn context_fit(&self, path: &Path) -> ContextFit;

    /// The window `path` was trained for, the most it launches with unless
    /// the user saved another; `None` when its header does not say.
    fn trained_window(&self, path: &Path) -> Option<u32>;
}

/// How much of a local model's window fits this machine's memory: `None`
/// where the machine does not report its memory or the header cannot say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextFit {
    /// With the KV cache at f16, llama-server's default.
    pub tokens: Option<u32>,
    /// With the KV cache quantized to q8_0.
    pub tokens_with_kv_quantization: Option<u32>,
}

/// The budget of the app's bundled servers: what the platform reports for
/// the device they run on, less what the running servers and the app's own
/// models hold, by the arithmetic of the memory hint.
pub struct SidecarBudget {
    sidecar_runtime: Option<SidecarRuntime>,
    runtime: LlmRuntime,
}

impl SidecarBudget {
    /// `sidecar_runtime` is `None` where no server can start (tests), which
    /// leaves nothing to check.
    pub fn new(sidecar_runtime: Option<SidecarRuntime>, runtime: LlmRuntime) -> Self {
        Self {
            sidecar_runtime,
            runtime,
        }
    }

    fn devices(&self) -> &BackendDevices {
        &self.runtime.devices
    }

    /// The configuration the factory would start `path` with now, the machine
    /// it is priced on, and the header it was planned from, or `None` when no
    /// servers are tracked or the window is unknown.
    async fn plan(&self, path: &Path, launch: LocalServerOptions) -> Option<Plan> {
        let sidecar_runtime = self.sidecar_runtime.as_ref()?;
        let registry = Arc::clone(sidecar_runtime.registry()?);
        let capabilities = detect_capabilities_with_sidecar(sidecar_runtime, self.devices()).await;
        let info = read_model_info(path);
        let held = registry.other_models_gpu_bytes(path, &capabilities);
        let config = starting_config(path, -1, launch, &capabilities, info.as_ref(), held)?;
        let config = registry.running_alike(&config).unwrap_or(config);
        Some(Plan {
            config,
            capabilities,
            registry,
            info,
        })
    }
}

#[async_trait]
impl GpuBudget for SidecarBudget {
    async fn admission(&self, path: &Path, launch: LocalServerOptions) -> Admission {
        let Some(plan) = self.plan(path, launch).await else {
            return Admission::Unmetered;
        };
        plan.registry.admission(&plan.config, &plan.capabilities)
    }

    async fn server_admission(&self, config: &SidecarConfig) -> Admission {
        let Some(sidecar_runtime) = self.sidecar_runtime.as_ref() else {
            return Admission::Unmetered;
        };
        let Some(registry) = sidecar_runtime.registry() else {
            return Admission::Unmetered;
        };
        let capabilities = detect_capabilities_with_sidecar(sidecar_runtime, self.devices()).await;
        registry.admission(config, &capabilities)
    }

    async fn context_fit(&self, path: &Path) -> ContextFit {
        let Some(plan) = self.plan(path, LocalServerOptions::default()).await else {
            return ContextFit::default();
        };
        let held = plan
            .registry
            .other_models_gpu_bytes(path, &plan.capabilities);
        let fits = |config: &SidecarConfig| {
            memory_hint(config, &plan.capabilities, held, plan.info.as_ref())
                .and_then(|hint| hint.fits_window)
        };
        // The quantized server differs from the planned one in nothing else.
        let mut quantized = plan.config.clone();
        quantized.kv_cache_quantization = true;
        ContextFit {
            tokens: fits(&plan.config),
            tokens_with_kv_quantization: fits(&quantized),
        }
    }

    fn trained_window(&self, path: &Path) -> Option<u32> {
        read_model_info(path).and_then(|info| info.trained_context_length)
    }
}

/// What [`SidecarBudget::plan`] arrives at.
struct Plan {
    config: SidecarConfig,
    capabilities: SystemCapabilities,
    registry: Arc<SidecarRegistry>,
    info: Option<GgufModelInfo>,
}

/// Log an admission decision for `model` as `model.admission`, with the
/// idle models evicted to reach it.
pub(super) fn log(model: &str, outcome: Admission, evicted: &[(String, u64)]) {
    match outcome {
        Admission::Fits { needed, spare }
        | Admission::Tight { needed, spare }
        | Admission::Short { needed, spare } => {
            tracing::info!(
                model,
                needed_bytes = needed.total(),
                spare_bytes = spare,
                window = needed.window,
                ?evicted,
                outcome = if matches!(outcome, Admission::Fits { .. }) {
                    "fits"
                } else {
                    "short; starting anyway"
                },
                "model.admission"
            );
        }
        Admission::Shared => {
            tracing::debug!(model, outcome = "shared", "model.admission");
        }
        Admission::NoOffload => {
            tracing::debug!(model, outcome = "cpu", "model.admission");
        }
        Admission::Unmetered => {
            tracing::info!(
                model,
                outcome = "skipped",
                reason = "the GPU does not report its memory",
                "model.admission"
            );
        }
    }
}
