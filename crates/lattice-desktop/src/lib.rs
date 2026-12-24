// Production code denies these lints in Cargo.toml. Tests may use panics and
// unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![cfg_attr(test, allow(clippy::panic))]

//! Lattice's desktop backend.
//!
//! Product behavior lives in [`features`], grouped by capability (conversation,
//! embedding, search, learning, and so on). A feature owns its commands, use
//! cases, services, and repositories. Cross-feature contracts and ports, shared
//! business types, and foundational utilities live in the [`lattice_core`]
//! crate, which this crate depends on and which never depends on it.
//!
//! [`infrastructure`] contains reusable technical implementations: persistence,
//! messaging, model caching, filesystem access, security, and setup steps.
//! [`interfaces`] wires dependencies and exposes shared command adapters;
//! [`plugins`] registers the feature-owned Tauri plugins. [`bootstrap`] is the
//! composition root: the startup sequence and shutdown, which only the entry
//! points call.
//!
//! Cross-feature dependencies go through core ports and contracts;
//! `feature-edge` and `feature-cycle` are held at zero, with only 6 explicit
//! reasoned edges allowed in `scripts/rust-architecture-check/feature-graph.txt`.
//!
//! Keep database access behind repositories and dependency direction enforced
//! by `scripts/check-rust-layer-boundaries.sh`. See `CONTRIBUTING.md` for the
//! module placement rules and verification commands.
//!
//! The desktop entry point is `main.rs`. Developer executables live in `bin/`;
//! `desktop_e2e/` belongs to the instrumented executable, not this library.

#![deny(unsafe_code)]

/// Product capabilities, each owning its feature-specific implementation.
pub mod features;

pub use crate::features::search::use_cases::{HybridSearchUseCase, SemanticSearchUseCase};

/// Reusable technical implementations and setup steps.
pub mod infrastructure;

/// The composition root: startup and shutdown. Only entry points use it.
pub mod bootstrap;

pub use infrastructure::{
    extraction, file_system, ml, observability, persistence, security, services,
};

/// Shared IPC adapters and dependency injection.
pub mod interfaces;

pub use interfaces::di::Container;

/// Registration of feature-owned Tauri plugins.
pub mod plugins;

use lattice_core::shared::error::{AppError, Result};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// Get the directory where ML models are stored.
///
/// Returns the application data directory joined with "models".
///
/// # Errors
///
/// Returns an error if the app data directory cannot be determined.
pub fn get_model_dir(app: &AppHandle) -> Result<PathBuf> {
    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|e| AppError::Other(format!("Failed to get app data directory: {}", e)))?;
    Ok(app_data.join("models"))
}

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Library name
pub const NAME: &str = env!("CARGO_PKG_NAME");

// Test modules (public for test utilities)
#[cfg(test)]
pub mod tests;

// Unit tests for lib.rs metadata
#[cfg(test)]
mod lib_tests {
    use super::*;

    #[test]
    fn test_version_exists() {
        assert!(!VERSION.is_empty());
        assert_eq!(NAME, "lattice-desktop");
    }
}
