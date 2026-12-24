//! # LLM engine
//!
//! Local and remote LLM inference: clients, catalog, GGUF metadata, system
//! capabilities, bundled `llama-server` sidecar management, scheduling,
//! instance pooling, warm-up tracking, and model management use cases.

pub mod activity;
pub mod backend;
pub mod cloud;
pub mod dto;
pub mod engine;
pub mod fitting;
pub mod instances;
pub mod llama_cpp;
pub mod loading;
pub mod openai_chat;
pub mod resend;
pub mod scheduler;
pub mod use_cases;
pub mod warmup;

#[cfg(test)]
mod dialect_tests;
