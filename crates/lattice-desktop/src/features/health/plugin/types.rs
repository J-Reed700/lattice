//! Health plugin DTOs with TypeScript generation

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct HealthStatus {
    pub status: String,
    pub database: bool,
    pub embedding_model: bool,
    pub llm: bool,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct SystemStats {
    pub total_documents: i64,
    pub total_chunks: i64,
    pub total_tags: i64,
    pub storage_size_bytes: i64,
}

/// One line of the backend's file log. Lines that do not match the log format
/// carry only `message` (the raw line) and an `Unknown` level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct BackendLogEntry {
    pub timestamp: Option<String>,
    pub level: BackendLogLevel,
    pub target: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum BackendLogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Ok,
    Warning,
    Error,
    Unconfigured,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HardwareDiagnostics {
    pub platform: String,
    pub cpu_architecture: String,
    pub cpu_model: Option<String>,
    pub cpu_cores: u32,
    pub apple_silicon: bool,
    pub total_ram_gb: f64,
    pub available_ram_gb: f64,
    pub acceleration_backend: String,
    pub gpu_name: Option<String>,
    pub gpu_vram_gb: Option<f64>,
    pub unified_memory: bool,
    pub recommended_quantization_tier: String,
    pub recommended_quantization_detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDiagnostics {
    pub status: DiagnosticSeverity,
    pub binary_name: String,
    pub resolved_path: String,
    pub exists: bool,
    pub executable: bool,
    pub version: Option<String>,
    pub summary: String,
    pub actionable_fix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelRuntimeDiagnostics {
    pub status: DiagnosticSeverity,
    pub provider: String,
    pub model_name: Option<String>,
    pub model_id: Option<String>,
    pub endpoint: Option<String>,
    pub reachable: bool,
    pub loaded: bool,
    pub available_models: Vec<String>,
    pub summary: String,
    pub actionable_fix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingRuntimeDiagnostics {
    pub status: DiagnosticSeverity,
    pub model_name: Option<String>,
    pub model_id: Option<String>,
    pub loaded: bool,
    pub model_dimension: Option<u32>,
    pub summary: String,
    pub actionable_fix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VectorIndexDiagnostics {
    pub status: DiagnosticSeverity,
    pub bound_identity: Option<String>,
    pub index_dimension: u32,
    pub model_dimension: Option<u32>,
    pub dimension_compatible: bool,
    pub indexed_vectors: u64,
    pub total_chunks: u64,
    pub compression: String,
    pub summary: String,
    pub actionable_fix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LoadedRuntimeModel {
    pub name: String,
    pub provider: String,
    pub context_tokens: u32,
    pub in_flight: u32,
    pub degraded: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalAiDiagnostics {
    /// `"healthy"`, `"degraded"`, or `"action_required"`.
    pub overall_status: String,
    pub checked_at: String,
    pub hardware: HardwareDiagnostics,
    pub sidecar: SidecarDiagnostics,
    pub chat_model: ModelRuntimeDiagnostics,
    pub embedding_model: EmbeddingRuntimeDiagnostics,
    pub vector_index: VectorIndexDiagnostics,
    pub loaded_runtime_models: Vec<LoadedRuntimeModel>,
}
