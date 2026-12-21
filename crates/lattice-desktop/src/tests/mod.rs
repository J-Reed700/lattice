//! Test Module
//!
//! Contains integration tests and test utilities for the Lattice crate.

// Common test utilities module (used by all tests)
pub mod common;
pub mod live_llama_cpp;

// The bundled llama-server, started with the app's own flags (ignored smoke tests)
#[cfg(test)]
pub mod bundled_llama_server;

// Plugin smoke tests
#[cfg(test)]
pub mod plugins;

// Real shipped-harness evaluations (deterministic CI + ignored live-model runs)
#[cfg(test)]
pub mod harness_evals;
