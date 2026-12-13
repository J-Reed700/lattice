//! Pure Local AI Diagnostics ("Doctor") scoring and evaluation helpers.
//!
//! Keeps all diagnostic rules decoupled from other feature modules and the DI
//! container; cross-feature orchestration over `Container` lives in
//! `crate::interfaces::local_ai_doctor`.

use crate::features::health::plugin::types::{
    DiagnosticSeverity, EmbeddingRuntimeDiagnostics, HardwareDiagnostics, ModelRuntimeDiagnostics,
    SidecarDiagnostics, VectorIndexDiagnostics,
};
use crate::infrastructure::vector_index::{VectorIndexCompression, VectorQuantization};

/// Pure quantization-tier recommender derived from the machine's effective
/// accelerator or RAM budget.
pub(crate) fn recommend_quantization_tier(
    effective_memory_gb: f64,
    has_gpu: bool,
    unified_memory: bool,
) -> (String, String) {
    if has_gpu && effective_memory_gb >= 48.0 {
        (
            "Q8_0 / Q6_K (High precision)".to_string(),
            format!(
                "{:.0} GB {} memory comfortably runs 14B–32B+ models at Q6_K or Q8_0.",
                effective_memory_gb,
                if unified_memory { "unified" } else { "VRAM" }
            ),
        )
    } else if has_gpu && effective_memory_gb >= 24.0 {
        (
            "Q6_K / Q4_K_M (High quality)".to_string(),
            format!(
                "{:.0} GB {} memory fits 8B–24B models cleanly at Q4_K_M or 7B–14B at Q6_K.",
                effective_memory_gb,
                if unified_memory { "unified" } else { "VRAM" }
            ),
        )
    } else if has_gpu && effective_memory_gb >= 14.0 {
        (
            "Q4_K_M (Balanced 7B–14B)".to_string(),
            format!(
                "{:.0} GB {} memory is ideal for 7B–14B models at Q4_K_M with room for context.",
                effective_memory_gb,
                if unified_memory { "unified" } else { "VRAM" }
            ),
        )
    } else if has_gpu && effective_memory_gb >= 8.0 {
        (
            "Q4_K_M / Q4_K_S (Compact 3B–8B)".to_string(),
            format!(
                "{:.0} GB {} memory fits 3B–8B models at Q4_K_M or Q4_K_S alongside embeddings.",
                effective_memory_gb,
                if unified_memory { "unified" } else { "VRAM" }
            ),
        )
    } else if effective_memory_gb >= 16.0 {
        (
            "Q4_K_S / IQ4_XS (CPU-friendly 3B–8B)".to_string(),
            format!(
                "{:.0} GB system RAM without dedicated GPU offload; prefer compact Q4_K_S or IQ4_XS models for responsive speed.",
                effective_memory_gb
            ),
        )
    } else {
        (
            "IQ4_XS / Q3_K_M (Lightweight ≤4B)".to_string(),
            format!(
                "{:.0} GB available memory; use lightweight ≤4B quantized models (IQ4_XS / Q3_K_M) to avoid swapping.",
                effective_memory_gb
            ),
        )
    }
}

/// Format a `VectorIndexCompression` setting as a concise human-readable label.
pub(crate) fn describe_compression(compression: &VectorIndexCompression) -> String {
    match compression {
        VectorIndexCompression::None => "Full (f32)".to_string(),
        VectorIndexCompression::Truncated {
            dims, quantization, ..
        } => {
            let quant = match quantization {
                VectorQuantization::F32 => "f32",
                VectorQuantization::I8 => "i8",
            };
            format!("Truncated ({dims}d, {quant})")
        }
    }
}

/// Feature-agnostic hardware facts fed into [`build_hardware_diagnostics`].
#[derive(Debug, Clone)]
pub(crate) struct HardwareFacts {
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
    pub has_gpu: bool,
}

/// Build the structured hardware diagnostics card from probed facts.
pub(crate) fn build_hardware_diagnostics(facts: HardwareFacts) -> HardwareDiagnostics {
    let effective_memory_gb = if facts.has_gpu {
        facts.gpu_vram_gb.unwrap_or(facts.total_ram_gb)
    } else {
        facts.total_ram_gb
    };
    let (recommended_quantization_tier, recommended_quantization_detail) =
        recommend_quantization_tier(effective_memory_gb, facts.has_gpu, facts.unified_memory);

    HardwareDiagnostics {
        platform: facts.platform,
        cpu_architecture: facts.cpu_architecture,
        cpu_model: facts.cpu_model,
        cpu_cores: facts.cpu_cores,
        apple_silicon: facts.apple_silicon,
        total_ram_gb: round_one_decimal(facts.total_ram_gb),
        available_ram_gb: round_one_decimal(facts.available_ram_gb),
        acceleration_backend: facts.acceleration_backend,
        gpu_name: facts.gpu_name,
        gpu_vram_gb: facts.gpu_vram_gb.map(round_one_decimal),
        unified_memory: facts.unified_memory,
        recommended_quantization_tier,
        recommended_quantization_detail,
    }
}

fn round_one_decimal(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Evaluate overall status from all diagnostic subsystems.
pub(crate) fn compute_overall_status(
    sidecar: &SidecarDiagnostics,
    chat: &ModelRuntimeDiagnostics,
    embedding: &EmbeddingRuntimeDiagnostics,
    vector_index: &VectorIndexDiagnostics,
) -> String {
    let severities = [
        sidecar.status,
        chat.status,
        embedding.status,
        vector_index.status,
    ];
    if severities.contains(&DiagnosticSeverity::Error) {
        "action_required".to_string()
    } else if severities.contains(&DiagnosticSeverity::Warning)
        || severities.contains(&DiagnosticSeverity::Unconfigured)
    {
        "degraded".to_string()
    } else {
        "healthy".to_string()
    }
}

/// Match an Ollama model tag, treating an omitted tag as `:latest`.
pub(crate) fn ollama_model_matches(available: &[String], requested: &str) -> bool {
    let trimmed = requested.trim();
    if trimmed.is_empty() {
        return false;
    }
    let with_latest = if trimmed.contains(':') {
        None
    } else {
        Some(format!("{trimmed}:latest"))
    };
    available
        .iter()
        .any(|m| m == trimmed || with_latest.as_deref() == Some(m.as_str()))
}

/// Evaluate local chat model diagnostics without ever blaming "model does not
/// exist" when the sidecar binary itself is missing or unusable.
pub(crate) fn evaluate_local_chat(
    active_model: Option<(&str, &str, Option<&std::path::Path>)>,
    sidecar: &SidecarDiagnostics,
    loaded: Option<(u32, Option<&str>)>,
    provider: &str,
) -> ModelRuntimeDiagnostics {
    let Some((model_name, model_id, loadable_path)) = active_model else {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Unconfigured,
            provider: provider.to_string(),
            model_name: None,
            model_id: None,
            endpoint: None,
            reachable: sidecar.status == DiagnosticSeverity::Ok,
            loaded: false,
            available_models: Vec::new(),
            summary: "No local chat model is active.".to_string(),
            actionable_fix: Some(
                "Assign a downloaded GGUF model to the Chat role in Settings → Downloaded."
                    .to_string(),
            ),
        };
    };

    if sidecar.status == DiagnosticSeverity::Error {
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Error,
            provider: provider.to_string(),
            model_name: Some(model_name.to_string()),
            model_id: Some(model_id.to_string()),
            endpoint: None,
            reachable: false,
            loaded: false,
            available_models: Vec::new(),
            summary: format!(
                "Cannot start local chat model '{model_name}': the bundled llama-server sidecar is unavailable."
            ),
            actionable_fix: sidecar.actionable_fix.clone(),
        };
    }

    if !loadable_path.is_some_and(std::path::Path::is_file) {
        let missing_display = loadable_path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "unknown path".to_string());
        return ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Error,
            provider: provider.to_string(),
            model_name: Some(model_name.to_string()),
            model_id: Some(model_id.to_string()),
            endpoint: None,
            reachable: true,
            loaded: false,
            available_models: Vec::new(),
            summary: format!(
                "Local chat model '{model_name}' file is missing on disk ({missing_display})."
            ),
            actionable_fix: Some(
                "Re-download the model in Settings → Models or choose another model in Settings → Downloaded."
                    .to_string(),
            ),
        };
    }

    match loaded {
        Some((ctx, Some(degraded))) => ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Warning,
            provider: provider.to_string(),
            model_name: Some(model_name.to_string()),
            model_id: Some(model_id.to_string()),
            endpoint: Some("bundled llama-server".to_string()),
            reachable: true,
            loaded: true,
            available_models: Vec::new(),
            summary: format!("Loaded in degraded mode ({}k ctx): {degraded}", ctx / 1024),
            actionable_fix: Some(
                "Lower the model's context length in Settings → Downloaded or offload unused models, then click Reconnect & Reload."
                    .to_string(),
            ),
        },
        Some((ctx, None)) => ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Ok,
            provider: provider.to_string(),
            model_name: Some(model_name.to_string()),
            model_id: Some(model_id.to_string()),
            endpoint: Some("bundled llama-server".to_string()),
            reachable: true,
            loaded: true,
            available_models: Vec::new(),
            summary: format!(
                "Loaded and ready on bundled llama-server ({ctx} tokens context)."
            ),
            actionable_fix: None,
        },
        None => ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Ok,
            provider: provider.to_string(),
            model_name: Some(model_name.to_string()),
            model_id: Some(model_id.to_string()),
            endpoint: Some("bundled llama-server".to_string()),
            reachable: true,
            loaded: false,
            available_models: Vec::new(),
            summary: "Verified on disk and ready to load on demand (click Reconnect & Reload to pre-warm)."
                .to_string(),
            actionable_fix: None,
        },
    }
}

/// Evaluate vector index readiness and embedding dimension compatibility.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_vector_index(
    is_bound: bool,
    bound_identity: Option<String>,
    index_dimension: u32,
    model_dimension: Option<u32>,
    indexed_vectors: u64,
    total_chunks: u64,
    compression: String,
    embedding_unconfigured: bool,
) -> VectorIndexDiagnostics {
    let dimension_compatible = match (is_bound, model_dimension) {
        (true, Some(model_dim)) => index_dimension == model_dim,
        _ => true,
    };

    let (status, summary, actionable_fix) = if !dimension_compatible {
        (
            DiagnosticSeverity::Error,
            format!(
                "Vector index dimension ({index_dimension}d) does not match active embedding model ({}d).",
                model_dimension.unwrap_or(0)
            ),
            Some(
                "Click Reconnect & Reload to hot-rebind the vector index to the active embedding model without restarting."
                    .to_string(),
            ),
        )
    } else if embedding_unconfigured {
        (
            DiagnosticSeverity::Warning,
            if total_chunks > 0 {
                format!("{total_chunks} chunk(s) in library awaiting an active embedding model.")
            } else {
                "Index idle until an embedding model is activated.".to_string()
            },
            Some(
                "Activate an embedding model in Settings → Downloaded to enable semantic indexing."
                    .to_string(),
            ),
        )
    } else if !is_bound {
        (
            DiagnosticSeverity::Warning,
            "Vector index is not yet bound to the active embedding model.".to_string(),
            Some(
                "Click Reconnect & Reload to load the embedding model and bind the vector index immediately."
                    .to_string(),
            ),
        )
    } else if total_chunks > 0 && indexed_vectors < total_chunks {
        (
            DiagnosticSeverity::Warning,
            format!(
                "Bound ({index_dimension}d, {compression}) · {indexed_vectors} of {total_chunks} chunk(s) indexed."
            ),
            Some(
                "Click Reconnect & Reload to backfill remaining vectors into the active generation."
                    .to_string(),
            ),
        )
    } else {
        (
            DiagnosticSeverity::Ok,
            format!(
                "Ready ({index_dimension}d, {compression}) · {indexed_vectors} indexed vector(s) across {total_chunks} chunk(s)."
            ),
            None,
        )
    };

    VectorIndexDiagnostics {
        status,
        bound_identity,
        index_dimension,
        model_dimension,
        dimension_compatible,
        indexed_vectors,
        total_chunks,
        compression,
        summary,
        actionable_fix,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_silicon_reports_metal_unified_memory_and_high_quantization_tier() {
        let hw = build_hardware_diagnostics(HardwareFacts {
            platform: "macOS".to_string(),
            cpu_architecture: "aarch64".to_string(),
            cpu_model: Some("Apple M3 Pro".to_string()),
            cpu_cores: 12,
            apple_silicon: true,
            total_ram_gb: 36.0,
            available_ram_gb: 24.0,
            acceleration_backend: "Metal".to_string(),
            gpu_name: Some("Apple M3 Pro".to_string()),
            gpu_vram_gb: Some(27.0),
            unified_memory: true,
            has_gpu: true,
        });
        assert!(hw.apple_silicon);
        assert!(hw.unified_memory);
        assert_eq!(hw.acceleration_backend, "Metal");
        assert!(hw.recommended_quantization_tier.contains("Q6_K"));
        assert_eq!(hw.gpu_vram_gb, Some(27.0));
    }

    #[test]
    fn cpu_only_low_ram_recommends_lightweight_quantization_tier() {
        let hw = build_hardware_diagnostics(HardwareFacts {
            platform: "Linux".to_string(),
            cpu_architecture: "x86_64".to_string(),
            cpu_model: Some("Intel i5".to_string()),
            cpu_cores: 4,
            apple_silicon: false,
            total_ram_gb: 8.0,
            available_ram_gb: 6.0,
            acceleration_backend: "CPU only".to_string(),
            gpu_name: None,
            gpu_vram_gb: None,
            unified_memory: false,
            has_gpu: false,
        });
        assert!(!hw.apple_silicon);
        assert_eq!(hw.acceleration_backend, "CPU only");
        assert!(hw.recommended_quantization_tier.contains("IQ4_XS"));
    }

    #[test]
    fn vector_index_dimension_mismatch_is_flagged_with_zero_restart_fix() {
        let diag = evaluate_vector_index(
            true,
            Some("sha256:old".to_string()),
            384,
            Some(1024),
            50,
            50,
            "Full (f32)".to_string(),
            false,
        );
        assert_eq!(diag.status, DiagnosticSeverity::Error);
        assert!(!diag.dimension_compatible);
        assert!(diag.summary.contains("384d"));
        assert!(diag.summary.contains("1024d"));
        assert!(diag
            .actionable_fix
            .as_deref()
            .unwrap()
            .contains("Reconnect & Reload"));
    }

    #[test]
    fn ollama_model_matching_handles_implicit_latest_tag() {
        let models = vec!["llama3.2:latest".to_string(), "qwen2.5:7b".to_string()];
        assert!(ollama_model_matches(&models, "llama3.2"));
        assert!(ollama_model_matches(&models, "llama3.2:latest"));
        assert!(ollama_model_matches(&models, "qwen2.5:7b"));
        assert!(!ollama_model_matches(&models, "qwen2.5:14b"));
        assert!(!ollama_model_matches(&models, ""));
    }

    #[test]
    fn missing_sidecar_is_blamed_clearly_not_model_does_not_exist() {
        let sidecar = SidecarDiagnostics {
            status: DiagnosticSeverity::Error,
            binary_name: "llama-server".to_string(),
            resolved_path: "/opt/lattice/llama-server".to_string(),
            exists: false,
            executable: false,
            version: None,
            summary: "Bundled llama-server sidecar binary is missing".to_string(),
            actionable_fix: Some("Reinstall Lattice.".to_string()),
        };
        let path = std::path::PathBuf::from("/tmp/nonexistent-qwen3.gguf");
        let chat = evaluate_local_chat(
            Some(("Qwen3 8B", "qwen3-8b", Some(path.as_path()))),
            &sidecar,
            None,
            "local",
        );
        assert_eq!(chat.status, DiagnosticSeverity::Error);
        assert!(chat.summary.contains("llama-server sidecar is unavailable"));
        assert!(!chat.summary.to_lowercase().contains("does not exist"));
        assert_eq!(chat.actionable_fix.as_deref(), Some("Reinstall Lattice."));
    }

    #[test]
    fn overall_status_prioritizes_errors_then_warnings() {
        let ok_sidecar = SidecarDiagnostics {
            status: DiagnosticSeverity::Ok,
            binary_name: "llama-server".into(),
            resolved_path: "/bin/llama-server".into(),
            exists: true,
            executable: true,
            version: Some("b9000".into()),
            summary: "Ready".into(),
            actionable_fix: None,
        };
        let ok_chat = ModelRuntimeDiagnostics {
            status: DiagnosticSeverity::Ok,
            provider: "local".into(),
            model_name: Some("Qwen3".into()),
            model_id: Some("qwen3".into()),
            endpoint: None,
            reachable: true,
            loaded: true,
            available_models: vec![],
            summary: "Ready".into(),
            actionable_fix: None,
        };
        let ok_embed = EmbeddingRuntimeDiagnostics {
            status: DiagnosticSeverity::Ok,
            model_name: Some("Qwen3 Embed".into()),
            model_id: Some("qwen3-embed".into()),
            loaded: true,
            model_dimension: Some(1024),
            summary: "Ready".into(),
            actionable_fix: None,
        };
        let ok_index = evaluate_vector_index(
            true,
            Some("sha256:a".into()),
            1024,
            Some(1024),
            10,
            10,
            "Full (f32)".into(),
            false,
        );

        assert_eq!(
            compute_overall_status(&ok_sidecar, &ok_chat, &ok_embed, &ok_index),
            "healthy"
        );

        let mut warn_index = ok_index.clone();
        warn_index.status = DiagnosticSeverity::Warning;
        assert_eq!(
            compute_overall_status(&ok_sidecar, &ok_chat, &ok_embed, &warn_index),
            "degraded"
        );

        let mut err_chat = ok_chat;
        err_chat.status = DiagnosticSeverity::Error;
        assert_eq!(
            compute_overall_status(&ok_sidecar, &err_chat, &ok_embed, &ok_index),
            "action_required"
        );
    }
}
