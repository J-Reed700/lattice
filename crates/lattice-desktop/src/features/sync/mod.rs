//! End-to-end encrypted multi-device sync feature slice.
//!
//! Architecture:
//! - [`types`] — domain models, `lattice-sync` wire contracts, and ports
//!   (`SyncCrypto`, `SyncTransport`, `SyncStateStore`).
//! - [`crypto`] — Argon2id + HKDF-SHA256 + ChaCha20-Poly1305 AEAD envelopes.
//! - [`transport`] — HTTP client matching `crates/lattice-sync`'s routes.
//! - [`repository`] — SQLite persistence for config, outbox, documents, and conflicts.
//! - [`service`] — `SyncService` orchestration (register -> push -> pull -> ack -> conflicts).
//! - [`dto`], [`di`], [`plugin`] — Specta IPC DTOs, DI wiring, and Tauri plugin.

pub mod crypto;
pub mod di;
pub mod dto;
pub mod plugin;
pub mod repository;
pub mod service;
pub mod transport;
pub mod types;
