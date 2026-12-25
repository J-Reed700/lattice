//! Persistent chat conversations: CRUD on conversations and messages, the
//! conversation service and repository, memory/compaction, branching, synthesis,
//! and the transport-independent chat-with-RAG pipeline (`chat`).

pub mod activity;
pub mod branching;
pub mod branching_dto;
pub mod chat;
pub mod code_tangent;
pub mod compaction;
pub mod context_repository;
pub mod dto;
pub mod handoff;
pub mod knowledge_dto;
pub mod mapper;
pub mod memory;
pub mod memory_details;
pub mod memory_dto;
pub mod message_bookmark_dto;
pub mod model_availability;
pub mod queries;
pub mod repository;
pub mod service;
pub mod space_dto;
pub mod space_repository;
pub mod starters;
pub mod starters_dto;
pub mod starters_repository;
pub mod synthesis;
pub mod tangent_dto;
pub mod trait_def;
pub mod use_cases;
pub mod workspace_dto;

#[cfg(any(test, feature = "test-support"))]
pub mod mocks;

pub use trait_def::ConversationServiceTrait;
