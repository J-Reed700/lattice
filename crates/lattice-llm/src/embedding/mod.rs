//! # Embedding engine
//!
//! Text embedding generation on a bundled `llama-server`, tokenizer-based
//! passage splitting, family instruction prefixes, single-flight runtime
//! lifecycle, and embedding use cases.

pub mod activity;
pub mod dto;
pub mod input_policy;
pub mod llama_cpp;
pub mod loading;
pub mod prefixes;
pub mod runtime;
pub mod service;
pub mod use_cases;

#[cfg(any(test, feature = "test-support"))]
pub mod mocks;
