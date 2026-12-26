#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![deny(unsafe_code)]

//! # Backup (`lattice-backup`) engine
//!
//! Tauri-free database and encrypted off-device backup archive engine:
//! - [`adapter`] — SQLite implementation of `BackupPort`
//! - [`archive`] — encrypted `.lattice-backup` archive format, streaming AEAD
//!   crypto, key store, cloud-placeholder detection, snapshot/restore, and
//!   orchestration
//! - [`database_repository`] — SQLite inspection and snapshot cleanup queries
//! - [`dto`] — serializable backup and archive DTOs
//! - [`export_repository`] — read projections for Markdown/JSON exports
//! - [`scheduler`] — interval-based `BackupSchedulerPort` implementation
//! - [`use_cases`] — backup, restore, auto-backup, and export use cases

pub mod adapter;
pub mod archive;
pub mod database_repository;
pub mod dto;
pub mod export_repository;
pub mod scheduler;
pub mod use_cases;
