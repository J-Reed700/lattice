//! Shared HTTP clients, request profiles, and URL normalization.

pub mod auth_header;
pub mod client;
pub mod public_only;
pub mod url_identity;

pub use auth_header::{auth_header_map, may_forward_authorization};
pub use client::{loopback_client_builder, reqwest_client_builder};
pub use url_identity::{host_of, normalize_web_source_url};
