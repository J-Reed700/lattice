#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![cfg_attr(test, allow(clippy::panic))]
#![deny(unsafe_code)]

//! Local and remote LLM inference, bundled `llama-server` sidecar management,
//! embedding generation, and model download pipelines.
//!
//! This crate does not depend on the `tauri` runtime; it uses `tauri-utils`
//! only to find the running executable. Runtime handles (sidecar registry,
//! background shutdown scope, UI event sinks) are injected through traits and
//! value handles so both the desktop shell and headless eval/test harnesses can
//! drive the same engine.

pub mod download;
pub mod embedding;
pub mod file_cleanup;
pub mod llama_server;
pub mod llm;
pub mod ml;
pub mod model_paths;
