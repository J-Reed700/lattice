//! How the live tests reach their llama.cpp server. The settings file names
//! the connection and the header; the header value comes from the environment.

use lattice_core::application::contracts::settings::LLMSettingsDto;
use lattice_core::application::ports::llm_port::RemoteHeader;
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use std::sync::Arc;

/// `settings.llm` of the file `LATTICE_LLAMACPP_SETTINGS` names.
pub(crate) fn settings() -> Result<LLMSettingsDto> {
    let path = std::env::var("LATTICE_LLAMACPP_SETTINGS").map_err(|_| {
        AppError::InvalidConfig(
            "Set LATTICE_LLAMACPP_SETTINGS to the settings file the live tests read.".into(),
        )
    })?;
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    Ok(serde_json::from_value(file["settings"]["llm"].clone())?)
}

/// The header a live run sends to its llama.cpp server. The settings file
/// holds the header name; the value comes from the environment.
pub(crate) fn header(name: &str) -> Result<Option<RemoteHeader>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    match std::env::var("LATTICE_LLAMACPP_AUTH_HEADER_VALUE") {
        Ok(value) if !value.trim().is_empty() => Ok(Some(RemoteHeader {
            name: name.to_owned(),
            value: value.trim().to_owned(),
        })),
        _ => Err(AppError::InvalidConfig(format!(
            "The settings file names the header `{name}`; set LATTICE_LLAMACPP_AUTH_HEADER_VALUE to its value"
        ))),
    }
}

/// Build the scheduled `LLMPort` from `LATTICE_LLAMACPP_SETTINGS` and optional
/// `LATTICE_LLAMACPP_AUTH_HEADER_VALUE` for ignored live harness evaluations.
pub(crate) async fn live_model() -> Result<Arc<dyn LLMPort>> {
    let config = settings()?;
    let auth = header(&config.llama_cpp.auth_header_name)?;
    let schedulers = crate::features::llm::scheduler::SchedulerRegistry::default();
    Ok(
        crate::features::llm::llama_cpp::LlamaCppLlm::new(&config, auth)?
            .schedule(&schedulers)
            .await,
    )
}
