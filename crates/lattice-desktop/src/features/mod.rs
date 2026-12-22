//! # Features
//!
//! Vertical feature slices. Each feature is a self-contained module
//! that groups its use cases, adapters, DTOs, commands, and Tauri plugin
//! into a single directory.
//!
//! Features consume shared ports defined in `application/ports/` and
//! shared primitives from `core/` / `shared/`. They do not own cross-cutting
//! abstractions.

pub mod activity;
pub mod backup;
pub mod batch;
pub mod cache;
pub mod compare;
pub mod conversation;
pub mod corpus;
pub mod corpus_shape;
pub mod credentials;
pub mod daily_notes;
pub mod download;
pub mod edits;
pub mod embedding;
pub mod explorer;
pub mod extraction;
pub mod favorites;
pub mod file;
pub mod function_calling;
pub mod git_review;
pub mod health;
pub mod hub;
pub mod huggingface;
pub mod indexing;
pub mod initialization;
pub mod jobs;
pub mod llm;
pub mod memory;
pub mod mentions;
pub mod metrics;
pub mod model_management;
pub mod ocr;
pub mod qa;
pub mod recent;
pub mod references;
pub mod search;
pub mod settings;
pub mod speech;
pub mod stats;
pub mod summaries;
pub mod tags;
pub mod transcription;
pub mod updates;
pub mod vault;
pub mod web;

pub mod learning;
