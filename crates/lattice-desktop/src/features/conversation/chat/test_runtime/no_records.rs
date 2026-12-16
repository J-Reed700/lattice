//! Empty conversation-record store used when a chat test supplies neither
//! `vault` nor `records`.
//!
//! Non-tangent queries fail as unavailable databases while `tangent_focus`
//! inherits the trait default (`Ok(None)`), so ordinary and resumed turns run
//! without needing a SQLite schema.

use super::UNUSED;
use crate::features::conversation::chat::ports::{ChatRecords, MemoryVector};
use crate::features::conversation::workspace_dto::ConversationWebSourceSnapshotDto;
use lattice_core::application::contracts::search::{CorpusDocument, CorpusPassage};
use lattice_core::application::ports::conversation_memory::{
    CommittedMemorySnapshot, ConversationMemoryPort, ConversationMemoryReadPort,
    MemoryCommitCandidate, MemoryCommitError, MemoryCommitPreconditions, RecallCandidates,
    ResolvedSpan, SourcePage, SourceReadLimits, SourceSpanRef,
};
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::domain::conversation::memory::{
    ConversationMemoryState, MemoryItem, MemorySnapshot, SourceMessage, SuppressedSpan,
};
use lattice_core::domain::conversation::ChatModelChoice;
use lattice_core::shared::error::{AppError, Result};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct NoRecords;

#[async_trait::async_trait]
impl ConversationMemoryPort for NoRecords {
    async fn load_snapshot(&self, _conversation_id: &str) -> Result<MemorySnapshot> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn page_source_messages(
        &self,
        _conversation_id: &str,
        _after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn page_recent_source_messages(
        &self,
        _conversation_id: &str,
        _after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn read_source_spans(
        &self,
        _conversation_id: &str,
        _spans: &[SourceSpanRef],
        _limits: SourceReadLimits,
    ) -> Result<Vec<ResolvedSpan>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn suppressed_spans(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
    ) -> Result<Vec<SuppressedSpan>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn forgotten_labels(&self, _conversation_id: &str) -> Result<Vec<String>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn commit_memory(
        &self,
        _preconditions: &MemoryCommitPreconditions,
        _candidate: &MemoryCommitCandidate,
    ) -> std::result::Result<CommittedMemorySnapshot, MemoryCommitError> {
        Err(MemoryCommitError::Database(AppError::Database(
            UNUSED.into(),
        )))
    }
    async fn record_memory_error(&self, _conversation_id: &str, _code: &str) -> Result<()> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn mark_rebuild_required(&self, _conversation_id: &str, _code: &str) -> Result<()> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn page_inactive_items(
        &self,
        _conversation_id: &str,
        _offset: i64,
        _limit: i64,
    ) -> Result<Vec<MemoryItem>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn load_state(&self, _conversation_id: &str) -> Result<ConversationMemoryState> {
        Err(AppError::Database(UNUSED.into()))
    }
}

#[async_trait::async_trait]
impl ConversationMemoryReadPort for NoRecords {
    async fn search_source_messages(
        &self,
        _conversation_id: &str,
        _query: &str,
        _exact_terms: &[String],
        _limit: usize,
    ) -> Result<RecallCandidates> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn read_adjacent_turns(
        &self,
        _conversation_id: &str,
        _sequence: i64,
        _before: usize,
        _after: usize,
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn read_messages(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn read_sequence_range(
        &self,
        _conversation_id: &str,
        _from_sequence: i64,
        _to_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Err(AppError::Database(UNUSED.into()))
    }
}

#[async_trait::async_trait]
impl ChatRecords for NoRecords {
    async fn model_choice(&self, _conversation_id: &str) -> Result<ChatModelChoice> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn set_model_choice(
        &self,
        _conversation_id: &str,
        _choice: &ChatModelChoice,
    ) -> Result<()> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_document_scope(
        &self,
        _conversation_id: &str,
    ) -> Result<Option<(String, HashSet<String>)>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_catalog(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Vec<CorpusDocument>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_mean_chunk_chars(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Option<usize>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_openings(
        &self,
        _selected_ids: &[String],
        _allowed_ids: &HashSet<String>,
        _chunks_per_document: usize,
    ) -> Result<Vec<CorpusPassage>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_section_passages(
        &self,
        _identifiers: &[String],
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_locations(
        &self,
        _chunk_ids: &[String],
    ) -> Result<HashMap<String, (Option<String>, Option<u32>, bool)>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn retrieval_neighbors(
        &self,
        _chunk_id: &str,
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
    ) -> Result<Option<ConversationWebSourceSnapshotDto>> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn store_web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
        _title: Option<String>,
        _content: String,
        _truncated: bool,
    ) -> Result<()> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn add_cited_web_source(
        &self,
        _conversation_id: &str,
        _url: String,
        _title: Option<String>,
        _excerpt: Option<String>,
        _score: Option<f32>,
    ) -> Result<()> {
        Err(AppError::Database(UNUSED.into()))
    }
    async fn persist_memory_vector(&self, _vector: MemoryVector<'_>) -> Result<u64> {
        Err(AppError::Database(UNUSED.into()))
    }
    fn with_recall_embedding(
        &self,
        _embedding: Option<Arc<dyn EmbeddingPort>>,
    ) -> Arc<dyn ChatRecords> {
        Arc::new(Self)
    }
}
