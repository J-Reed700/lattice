//! The conversation records of a chat test that supplies neither `vault` nor
//! `records`.
//!
//! Every read and write fails as an unavailable database, except
//! `tangent_focus`, which reports an ordinary chat: resuming a turn asks for
//! it, so resumed turns run without a SQLite schema.

use super::UNUSED;
use crate::features::conversation::chat::ports::{ChatRecords, MemoryVector, TangentFocus};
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

fn unavailable<T>() -> Result<T> {
    Err(AppError::Database(UNUSED.into()))
}

#[async_trait::async_trait]
impl ConversationMemoryPort for NoRecords {
    async fn load_snapshot(&self, _conversation_id: &str) -> Result<MemorySnapshot> {
        unavailable()
    }
    async fn page_source_messages(
        &self,
        _conversation_id: &str,
        _after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        unavailable()
    }
    async fn page_recent_source_messages(
        &self,
        _conversation_id: &str,
        _after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        unavailable()
    }
    async fn read_source_spans(
        &self,
        _conversation_id: &str,
        _spans: &[SourceSpanRef],
        _limits: SourceReadLimits,
    ) -> Result<Vec<ResolvedSpan>> {
        unavailable()
    }
    async fn suppressed_spans(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
    ) -> Result<Vec<SuppressedSpan>> {
        unavailable()
    }
    async fn forgotten_labels(&self, _conversation_id: &str) -> Result<Vec<String>> {
        unavailable()
    }
    async fn commit_memory(
        &self,
        _preconditions: &MemoryCommitPreconditions,
        _candidate: &MemoryCommitCandidate,
    ) -> std::result::Result<CommittedMemorySnapshot, MemoryCommitError> {
        unavailable().map_err(MemoryCommitError::Database)
    }
    async fn record_memory_error(&self, _conversation_id: &str, _code: &str) -> Result<()> {
        unavailable()
    }
    async fn mark_rebuild_required(&self, _conversation_id: &str, _code: &str) -> Result<()> {
        unavailable()
    }
    async fn page_inactive_items(
        &self,
        _conversation_id: &str,
        _offset: i64,
        _limit: i64,
    ) -> Result<Vec<MemoryItem>> {
        unavailable()
    }
    async fn load_state(&self, _conversation_id: &str) -> Result<ConversationMemoryState> {
        unavailable()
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
        unavailable()
    }
    async fn read_adjacent_turns(
        &self,
        _conversation_id: &str,
        _sequence: i64,
        _before: usize,
        _after: usize,
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        unavailable()
    }
    async fn read_messages(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        unavailable()
    }
    async fn read_sequence_range(
        &self,
        _conversation_id: &str,
        _from_sequence: i64,
        _to_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        unavailable()
    }
}

#[async_trait::async_trait]
impl ChatRecords for NoRecords {
    async fn model_choice(&self, _conversation_id: &str) -> Result<ChatModelChoice> {
        unavailable()
    }
    async fn set_model_choice(
        &self,
        _conversation_id: &str,
        _choice: &ChatModelChoice,
    ) -> Result<()> {
        unavailable()
    }
    async fn retrieval_document_scope(
        &self,
        _conversation_id: &str,
    ) -> Result<Option<(String, HashSet<String>)>> {
        unavailable()
    }
    async fn retrieval_catalog(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Vec<CorpusDocument>> {
        unavailable()
    }
    async fn retrieval_mean_chunk_chars(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Option<usize>> {
        unavailable()
    }
    async fn retrieval_openings(
        &self,
        _selected_ids: &[String],
        _allowed_ids: &HashSet<String>,
        _chunks_per_document: usize,
    ) -> Result<Vec<CorpusPassage>> {
        unavailable()
    }
    async fn retrieval_section_passages(
        &self,
        _identifiers: &[String],
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        unavailable()
    }
    async fn retrieval_locations(
        &self,
        _chunk_ids: &[String],
    ) -> Result<HashMap<String, (Option<String>, Option<u32>, bool)>> {
        unavailable()
    }
    async fn retrieval_neighbors(
        &self,
        _chunk_id: &str,
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        unavailable()
    }
    async fn web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
    ) -> Result<Option<ConversationWebSourceSnapshotDto>> {
        unavailable()
    }
    async fn store_web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
        _title: Option<String>,
        _content: String,
        _truncated: bool,
    ) -> Result<()> {
        unavailable()
    }
    async fn add_cited_web_source(
        &self,
        _conversation_id: &str,
        _url: String,
        _title: Option<String>,
        _excerpt: Option<String>,
        _score: Option<f32>,
    ) -> Result<()> {
        unavailable()
    }
    async fn persist_memory_vector(&self, _vector: MemoryVector<'_>) -> Result<u64> {
        unavailable()
    }
    async fn tangent_focus(&self, _conversation_id: &str) -> Result<Option<TangentFocus>> {
        Ok(None)
    }
    fn with_recall_embedding(
        &self,
        _embedding: Option<Arc<dyn EmbeddingPort>>,
    ) -> Arc<dyn ChatRecords> {
        Arc::new(Self)
    }
}

/// Empty in-memory `ChatRecords` + `ConversationMemoryPort` for headless single-turn
/// harness evaluations that run without a SQLite database.
pub(crate) struct EmptyRecords;

#[async_trait::async_trait]
impl ConversationMemoryPort for EmptyRecords {
    async fn load_snapshot(&self, conversation_id: &str) -> Result<MemorySnapshot> {
        Ok(MemorySnapshot {
            state: ConversationMemoryState::empty(conversation_id),
            transcript_revision: 0,
            active_items: Vec::new(),
            summary: None,
            summary_through_sequence: None,
            latest_sequence: 0,
        })
    }
    async fn page_source_messages(
        &self,
        _conversation_id: &str,
        after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Ok(SourcePage {
            messages: Vec::new(),
            has_more: false,
            next_after_sequence: after_sequence,
        })
    }
    async fn page_recent_source_messages(
        &self,
        _conversation_id: &str,
        after_sequence: i64,
        _through_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Ok(SourcePage {
            messages: Vec::new(),
            has_more: false,
            next_after_sequence: after_sequence,
        })
    }
    async fn read_source_spans(
        &self,
        _conversation_id: &str,
        _spans: &[SourceSpanRef],
        _limits: SourceReadLimits,
    ) -> Result<Vec<ResolvedSpan>> {
        Ok(Vec::new())
    }
    async fn suppressed_spans(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
    ) -> Result<Vec<SuppressedSpan>> {
        Ok(Vec::new())
    }
    async fn forgotten_labels(&self, _conversation_id: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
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
        Ok(())
    }
    async fn mark_rebuild_required(&self, _conversation_id: &str, _code: &str) -> Result<()> {
        Ok(())
    }
    async fn page_inactive_items(
        &self,
        _conversation_id: &str,
        _offset: i64,
        _limit: i64,
    ) -> Result<Vec<MemoryItem>> {
        Ok(Vec::new())
    }
    async fn load_state(&self, conversation_id: &str) -> Result<ConversationMemoryState> {
        Ok(ConversationMemoryState::empty(conversation_id))
    }
}

#[async_trait::async_trait]
impl ConversationMemoryReadPort for EmptyRecords {
    async fn search_source_messages(
        &self,
        _conversation_id: &str,
        _query: &str,
        _exact_terms: &[String],
        _limit: usize,
    ) -> Result<RecallCandidates> {
        Ok(RecallCandidates {
            candidates: Vec::new(),
            lexical_ran: false,
            semantic_ran: false,
            index_error: None,
        })
    }
    async fn read_adjacent_turns(
        &self,
        _conversation_id: &str,
        _sequence: i64,
        _before: usize,
        _after: usize,
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        Ok(Vec::new())
    }
    async fn read_messages(
        &self,
        _conversation_id: &str,
        _message_ids: &[String],
        _limits: SourceReadLimits,
    ) -> Result<Vec<SourceMessage>> {
        Ok(Vec::new())
    }
    async fn read_sequence_range(
        &self,
        _conversation_id: &str,
        from_sequence: i64,
        _to_sequence: i64,
        _limits: SourceReadLimits,
    ) -> Result<SourcePage> {
        Ok(SourcePage {
            messages: Vec::new(),
            has_more: false,
            next_after_sequence: from_sequence,
        })
    }
}

#[async_trait::async_trait]
impl ChatRecords for EmptyRecords {
    async fn model_choice(&self, _conversation_id: &str) -> Result<ChatModelChoice> {
        Ok(ChatModelChoice::Default)
    }
    async fn set_model_choice(
        &self,
        _conversation_id: &str,
        _choice: &ChatModelChoice,
    ) -> Result<()> {
        Ok(())
    }
    async fn retrieval_document_scope(
        &self,
        _conversation_id: &str,
    ) -> Result<Option<(String, HashSet<String>)>> {
        Ok(None)
    }
    async fn retrieval_catalog(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Vec<CorpusDocument>> {
        Ok(Vec::new())
    }
    async fn retrieval_mean_chunk_chars(
        &self,
        _allowed_ids: &HashSet<String>,
    ) -> Result<Option<usize>> {
        Ok(None)
    }
    async fn retrieval_openings(
        &self,
        _selected_ids: &[String],
        _allowed_ids: &HashSet<String>,
        _chunks_per_document: usize,
    ) -> Result<Vec<CorpusPassage>> {
        Ok(Vec::new())
    }
    async fn retrieval_section_passages(
        &self,
        _identifiers: &[String],
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        Ok(Vec::new())
    }
    async fn retrieval_locations(
        &self,
        _chunk_ids: &[String],
    ) -> Result<HashMap<String, (Option<String>, Option<u32>, bool)>> {
        Ok(HashMap::new())
    }
    async fn retrieval_neighbors(
        &self,
        _chunk_id: &str,
        _allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>> {
        Ok(Vec::new())
    }
    async fn web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
    ) -> Result<Option<ConversationWebSourceSnapshotDto>> {
        Ok(None)
    }
    async fn store_web_source_snapshot(
        &self,
        _conversation_id: &str,
        _url: &str,
        _title: Option<String>,
        _content: String,
        _truncated: bool,
    ) -> Result<()> {
        Ok(())
    }
    async fn add_cited_web_source(
        &self,
        _conversation_id: &str,
        _url: String,
        _title: Option<String>,
        _excerpt: Option<String>,
        _score: Option<f32>,
    ) -> Result<()> {
        Ok(())
    }
    async fn persist_memory_vector(&self, _vector: MemoryVector<'_>) -> Result<u64> {
        Ok(0)
    }
    async fn tangent_focus(&self, _conversation_id: &str) -> Result<Option<TangentFocus>> {
        Ok(None)
    }
    fn with_recall_embedding(
        &self,
        _embedding: Option<Arc<dyn EmbeddingPort>>,
    ) -> Arc<dyn ChatRecords> {
        Arc::new(Self)
    }
}
