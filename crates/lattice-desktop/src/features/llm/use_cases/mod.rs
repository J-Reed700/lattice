//! Use cases for LLM model management and system capabilities.

pub use lattice_llm::llm::use_cases::{
    check_model_downloaded, delete_model, get_available_models, get_model_path,
    get_system_capabilities, list_models, CheckModelDownloadedUseCase, DeleteModelUseCase,
    GetAvailableModelsUseCase, GetModelPathUseCase, GetSystemCapabilitiesUseCase,
    ListDownloadedModelsUseCase,
};
pub mod download_model;
pub use download_model::DownloadModelUseCase;
