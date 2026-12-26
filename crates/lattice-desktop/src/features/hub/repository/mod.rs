//! SQLite repositories backing Memory Hub adapters.
//!
//! All `sqlx` queries and database access for `features::hub` live inside this
//! module to satisfy `scripts/rust-architecture-check` data-access rules.

pub mod audit_store;
pub mod cas_path_guard;
pub mod control_store;
pub mod grant_store;
pub mod ingest_repo;
pub mod ledger_apply;
pub mod manifest_repo;
pub mod memory_repo;
pub mod memory_sync_repo;
pub mod proposal_store;
pub mod provenance_repo;
pub mod pull_sync_memory;
pub mod pull_sync_store;
pub mod scope_sql;
pub mod search_repo;
pub mod sensitivity;
pub mod source_repo;
pub mod spoke_store;
pub mod staging_store;
