//! # Download engine
//!
//! Model file download pipeline: HTTP streaming with resume & checksum
//! verification, SQLite download session tracking, concurrent download manager,
//! domain events, and vision projector download helpers.

pub mod activity;
pub mod download_repository;
pub mod engine;
pub mod events;
pub mod manager;
pub mod vision_projector;

#[cfg(test)]
mod manager_tests;
