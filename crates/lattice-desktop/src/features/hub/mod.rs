//! Memory Hub desktop adapters and HTTP mount (design doc
//! `docs/design/2026-12-20-memory-hub.md`).

pub mod audit_log;
pub mod blob_staging;
pub mod di;
pub mod ingestor;
pub mod memory_recall;
pub mod repository;
pub mod scope;
pub mod search_adapter;
pub mod source_reader;
pub mod spoke_client;
pub mod uplink;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod uplink_tests;

pub use di::{mount_hub, HubConfig, HubHandle};
