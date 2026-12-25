//! LLM integration module.
//!
//! Provides clients for local LLM inference including llama.cpp and Ollama.
//! This module supports both HTTP-based clients and local GPU-accelerated inference.

// Engine sub-modules.
pub mod circuit_breaker;
pub mod compatibility;
pub mod factory;
pub mod generation_config;
pub mod gguf_metadata;
pub mod model_catalog_adapter;
pub mod model_storage_adapter;
pub mod models;
pub mod ollama_client;
pub mod sidecar_manager;
pub mod sidecar_pool;
pub mod thinking_policy;
pub mod types;
pub mod vision;

// Directory-backed sub-modules.
pub mod system;

pub use circuit_breaker::{
    CircuitBreaker, CircuitBreakerConfig, CircuitBreakerError, CircuitState,
};
pub use factory::{find_local_model, LLMConfig};
pub use generation_config::{GenerationConfig, SamplingProfile};
pub use model_catalog_adapter::HardcodedModelCatalog;
pub use model_storage_adapter::FilesystemModelStorage;
pub use models::{
    get_catalog, HardwareCapabilities, ModelCatalog, ModelFamily, ModelInfo, ModelRecommender,
    PerformanceTier, Quantization, RecommendedModel,
};
pub use ollama_client::OllamaClient;
pub use sidecar_manager::{SidecarConfig, SidecarHandle, SidecarManager};
pub use sidecar_pool::{Liveness, Origin, SharedProcesses};
pub use system::{detect_capabilities, GPUInfo, GPUVendor, Platform, SystemCapabilities};
pub use types::*;

/// Download progress tracking.
pub type DownloadProgress = lattice_core::domain::DownloadProgress;
