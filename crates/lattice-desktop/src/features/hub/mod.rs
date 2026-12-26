//! Memory Hub desktop adapters and HTTP mount (design doc
//! `docs/design/2026-12-20-memory-hub.md`).

pub mod audit_log;
pub mod blob_reader;
pub mod blob_staging;
pub mod commands;
pub mod di;
pub mod dto;
pub mod ingestor;
pub mod manifest_adapter;
pub mod memory_forwarding;
pub mod memory_recall;
pub mod memory_sync_feed;
pub mod memory_writer;
pub mod plugin;
pub mod provenance_lookup;
pub mod pull_sync;
mod reindex_queue;
pub mod repository;
pub mod review_queue;
pub mod runtime_host;
pub mod scope;
pub mod search_adapter;
pub mod source_reader;
pub mod spoke_client;
mod spoke_client_wire;
pub mod spoke_token;
pub mod spoke_trigger;
pub mod uplink;
mod upload_progress;

#[cfg(test)]
mod control_plane_tests;
#[cfg(test)]
mod correction_chain_tests;
#[cfg(test)]
mod outbound_tests;
#[cfg(test)]
mod proposal_tests;
#[cfg(test)]
mod pull_sync_tests;
#[cfg(test)]
mod round2_tests;
#[cfg(test)]
mod round3_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod uplink_tests;

pub use di::{mount_hub, HubConfig, HubHandle};
