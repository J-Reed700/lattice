//! Use cases for LLM model management and system capabilities.

pub use lattice_llm::llm::use_cases::{
    CheckModelDownloadedUseCase, DeleteModelUseCase, GetAvailableModelsUseCase,
    GetModelPathUseCase, GetSystemCapabilitiesUseCase, ListDownloadedModelsUseCase,
};
pub mod download_model;
pub use download_model::DownloadModelUseCase;
