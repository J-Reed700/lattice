//! Cross-cutting primitives grouped by responsibility.
//!
//! Product rules belong in `domain` or their owning feature. Shared modules
//! provide types, errors, IPC responses, encoding, filesystem and HTTP helpers,
//! persistence formatting, runtime support, and resilience policies.

pub mod citation_markers;
pub mod constants;
pub mod edits;
pub mod encoding;
pub mod error;
pub mod extraction;
pub mod fs;
pub mod fs_watch;
pub mod hash;
pub mod http;
pub mod ipc;
pub mod markdown_math;
pub mod markdown_media;
pub mod memory_admission;
pub mod path_safety;
pub mod persistence;
pub mod process;
pub mod protocol;
pub mod resilience;
pub mod runtime;
pub mod security;
pub mod stored_references;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod text;
pub mod types;
pub mod vector_ops;

pub use constants::*;
pub use encoding::canonical_json;
pub use error::{AppError, Result};
pub use ipc::{ApiError, ApiResult, ErrorCode};
pub use types::*;
