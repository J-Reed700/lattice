//! Dependencies the chat workflows are allowed to use. Composition lives in the feature DI adapter.
//!
//! Every dependency is a trait: the turn never sees a database pool, a concrete
//! web client or a concrete search use case, so a stage can be driven by fakes.
pub(crate) use super::TurnSource;
use crate::features::conversation::workspace_dto::ConversationWebSourceSnapshotDto;
use async_trait::async_trait;
use lattice_core::application::contracts::search::{CorpusDocument, CorpusPassage};
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult, ToolDefinition};
use lattice_core::application::contracts::turn_focus::TurnFocus;
use lattice_core::application::contracts::web::FetchUrlContentOutput;
use lattice_core::application::ports::conversation_memory::{
    ConversationMemoryPort, ConversationMemoryReadPort,
};
use lattice_core::application::ports::llm_port::{
    ModelRequirements, OptionalLlmLoader, PinnedModel,
};
use lattice_core::application::ports::{EmbeddingPort, LLMPort};
use lattice_core::application::services::model_contract::kept::{KeptNames, TurnNames};
use lattice_core::domain::conversation::ChatModelChoice;
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::error::Result;
use std::collections::HashSet;
use std::sync::Arc;

#[async_trait]
pub trait ChatModels: Send + Sync {
    /// The model a turn in `conversation_id` runs on, pinned for the turn:
    /// `request_override`, else the chat's choice, else the Settings default.
    async fn chat_llm_for(
        &self,
        conversation_id: &str,
        request_override: Option<&ModelRef>,
        requirements: ModelRequirements,
    ) -> Result<PinnedModel>;
    /// The Learning model, pinned for one job. Never a chat's choice or the
    /// chat default.
    async fn learning_llm(&self, requirements: ModelRequirements) -> Result<PinnedModel>;
    /// The Settings default chat model, for work that belongs to no chat.
    async fn default_chat_llm(&self) -> Result<Arc<dyn LLMPort>>;
    async fn get_or_load_router_llm(&self) -> Result<Arc<dyn LLMPort>>;
    /// The utility model, or `None` when none is configured. Loaders exist so
    /// work that outlives the turn can load it later; this is the eager form
    /// for callers that need the model now.
    async fn get_or_load_utility_llm(&self) -> Result<Option<Arc<dyn LLMPort>>>;
    /// The utility model, else the Settings default, for work the user did not
    /// ask for: `None` when using it would load a model on this machine.
    async fn unprompted_llm(&self) -> Result<Option<Arc<dyn LLMPort>>>;
    /// Loads the utility model, or `None` when none is configured. Owned, so
    /// work that outlives the turn can load it later.
    fn utility_llm_loader(&self) -> OptionalLlmLoader;
    async fn get_or_load_embedding(&self) -> Result<Arc<dyn EmbeddingPort>>;
}

/// What a turn reads and writes about its own conversation beyond the
/// conversation service: the retrieval scope, archived and cited web pages,
/// the memory ledger and its recall index.
#[async_trait]
pub trait ChatRecords: ConversationMemoryPort + ConversationMemoryReadPort {
    /// The model this chat asked for.
    async fn model_choice(&self, conversation_id: &str) -> Result<ChatModelChoice>;
    /// Record the model this chat asks for. Settings, every other chat and a
    /// turn already running are untouched.
    async fn set_model_choice(&self, conversation_id: &str, choice: &ChatModelChoice)
        -> Result<()>;
    /// The conversation's space and the documents a turn may read in it.
    async fn retrieval_document_scope(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, HashSet<String>)>>;
    async fn retrieval_catalog(&self, allowed_ids: &HashSet<String>)
        -> Result<Vec<CorpusDocument>>;
    /// The mean length, in characters, of the indexed passages within
    /// `allowed`, or `None` when it has none.
    async fn retrieval_mean_chunk_chars(
        &self,
        allowed_ids: &HashSet<String>,
    ) -> Result<Option<usize>>;
    /// The opening passages of each selected document, within `allowed`, up
    /// to `chunks_per_document` of each in reading order.
    async fn retrieval_openings(
        &self,
        selected_ids: &[String],
        allowed_ids: &HashSet<String>,
        chunks_per_document: usize,
    ) -> Result<Vec<CorpusPassage>>;
    /// The passages of the named sections, within `allowed`.
    async fn retrieval_section_passages(
        &self,
        identifiers: &[String],
        allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>>;
    /// Section, page and OCR flag of each chunk, keyed by chunk id.
    async fn retrieval_locations(
        &self,
        chunk_ids: &[String],
    ) -> Result<std::collections::HashMap<String, (Option<String>, Option<u32>, bool)>>;
    /// Passages beside `chunk_id` in its section, within `allowed`.
    async fn retrieval_neighbors(
        &self,
        chunk_id: &str,
        allowed: &HashSet<String>,
    ) -> Result<Vec<CorpusPassage>>;
    async fn web_source_snapshot(
        &self,
        conversation_id: &str,
        url: &str,
    ) -> Result<Option<ConversationWebSourceSnapshotDto>>;
    async fn store_web_source_snapshot(
        &self,
        conversation_id: &str,
        url: &str,
        title: Option<String>,
        content: String,
        truncated: bool,
    ) -> Result<()>;
    /// Keep a page an answer cited as the conversation's own context.
    async fn add_cited_web_source(
        &self,
        conversation_id: &str,
        url: String,
        title: Option<String>,
        excerpt: Option<String>,
        score: Option<f32>,
    ) -> Result<()>;
    async fn persist_memory_vector(&self, vector: MemoryVector<'_>) -> Result<u64>;
    /// The highlighted passage a tangent was opened on, when this conversation
    /// is a message tangent (or a standalone copy made from one). `None` for
    /// ordinary chats and code tangents (whose lines travel via `code_tangent_focus`).
    async fn tangent_focus(&self, _conversation_id: &str) -> Result<Option<TangentFocus>> {
        Ok(None)
    }
    /// The same records, recalling by meaning as well as by words.
    fn with_recall_embedding(
        &self,
        embedding: Option<Arc<dyn EmbeddingPort>>,
    ) -> Arc<dyn ChatRecords>;
}

/// Share of the model's context window the focused-passage reminder block may
/// occupy inside the current user turn (the full passage is also preserved in
/// the inherited history). Bound to model context-window capacity so normal
/// selections pass verbatim while multi-page highlights never crowd out small
/// local windows.
const TANGENT_FOCUS_CONTEXT_WINDOW_DIVISOR: usize = 4;

/// The passage the user highlighted to start a message tangent.
///
/// Carried as conversational data in the user turn, intent triage, and
/// retrieval helpers — never in the system prompt — so pronouns like "this" or
/// "that" resolve against the highlighted passage instead of the parent
/// conversation's initial question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TangentFocus {
    /// The exact trimmed passage the user highlighted.
    pub selected_text: String,
    /// True before the tangent has any completed turns of its own beyond the
    /// inherited parent context.
    pub is_opening_turn: bool,
}

impl TangentFocus {
    /// Prompt framing for the answering model, bounded only by a share of its
    /// context window.
    pub fn render_for_model(&self, llm: &dyn LLMPort) -> String {
        let max_tokens = llm.max_context_tokens() / TANGENT_FOCUS_CONTEXT_WINDOW_DIVISOR;
        let max_chars = (max_tokens > 0).then(|| {
            lattice_core::application::ports::llm_port::chars_within_tokens(
                max_tokens,
                llm.chars_per_token(),
            )
            .max(1)
        });
        self.render_prompt_block(max_chars)
    }

    /// Prompt framing for the answering model, optionally bounded to `max_chars`
    /// of passage text.
    pub fn render_prompt_block(&self, max_chars: Option<usize>) -> String {
        let passage = match max_chars {
            Some(limit) if self.selected_text.chars().count() > limit => {
                let truncated =
                    lattice_core::shared::text::safe_truncate(&self.selected_text, limit);
                format!("{truncated}\n[Passage continues in the quoted earlier message.]")
            }
            _ => self.selected_text.clone(),
        };
        let quoted = passage
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        if self.is_opening_turn {
            format!(
                "Focused tangent passage (the user highlighted this passage from an earlier reply to open this tangent):\n\
                 {quoted}\n\n\
                 Treat the earlier conversation messages only as background context. Answer the user's message below specifically about this highlighted passage — references like \"this\", \"that\", or \"it\" refer to the passage above, not the broader earlier question."
            )
        } else {
            format!(
                "Focused tangent passage (this tangent was opened on the following highlighted passage from an earlier reply):\n\
                 {quoted}\n\n\
                 Keep earlier parent conversation turns as background context and stay anchored to this passage and the tangent discussion following it unless the user shifts topics."
            )
        }
    }

    /// Single-entry context line for auxiliary classifiers and query planners
    /// so the highlighted passage is never truncated away by a long parent reply.
    pub fn classifier_context_entry(&self) -> String {
        format!(
            "Highlighted tangent passage (the user opened this tangent specifically on this passage): {}",
            self.selected_text.trim()
        )
    }
}

/// One message's embedding, as the memory index stores it.
pub struct MemoryVector<'a> {
    pub conversation_id: &'a str,
    pub vector_id: &'a str,
    pub message_id: &'a str,
    pub role: &'a str,
    pub content: &'a str,
    pub embedding: Vec<u8>,
    pub dimension: i64,
    pub embedding_model: &'a str,
    pub created_at: &'a str,
}

#[async_trait]
pub trait ChatStorage: Send + Sync {
    fn conversation_service(
        &self,
    ) -> Arc<dyn crate::features::conversation::ConversationServiceTrait>;
    fn conversation_history(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::ConversationHistoryPort>;
    fn conversation_context(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::conversation_context::ConversationContextPort>;
    fn document_scope(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::document_scope::DocumentScopePort>;
    fn document_repository(&self) -> Arc<dyn lattice_core::application::ports::DocumentRepository>;
    fn chunk_repository(&self) -> Arc<dyn lattice_core::application::ports::ChunkRepositoryPort>;
    fn chat_records(&self) -> Arc<dyn ChatRecords>;
    /// The memory ledger: what each conversation has already established.
    fn conversation_memory(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::conversation_memory::ConversationMemoryPort>;
    /// Trigger notifying the Memory Hub spoke forwarding queue after memory commits.
    /// Test runtimes keep the default no-op implementation.
    fn hub_spoke_trigger(&self) -> Arc<dyn lattice_core::application::ports::HubSpokeTriggerPort> {
        Arc::new(lattice_core::application::ports::NoopHubSpokeTrigger)
    }
    /// Ask for a frozen copy of a cited page (the Page view): saves its row and
    /// queues its capture job, nothing more. Failures are logged, never
    /// returned. Test runtimes keep this no-op.
    async fn ensure_page_snapshot(&self, conversation_id: &str, url: &str) {
        let _ = (conversation_id, url);
    }
    /// Pictures an answer shows: found and stored by `find_image`, attached
    /// when the answer is saved, released when its turn fails or its message
    /// or conversation is deleted.
    fn chat_images(&self) -> Arc<dyn lattice_core::application::ports::ChatImagesPort>;
    /// The per-conversation single-flight slots that keep one conversation
    /// from compacting twice at once. One per process, by construction.
    fn compaction_slots(&self) -> Arc<crate::features::conversation::memory::CompactionSlots>;
    /// The conversations a continue-in-new-chat handoff is summarizing.
    fn handoffs_in_flight(&self) -> Arc<crate::features::conversation::handoff::HandoffsInFlight>;
    /// Tangents, forks, truncation and the regenerate lift: the writes a
    /// conversation can branch with.
    fn conversation_branches(&self) -> Arc<dyn ConversationBranches>;
    /// The corpus-derived starter workflow: the space's document scope and the
    /// fingerprint cache with its aggregate reads.
    fn chat_starter_cache(&self) -> Arc<dyn ChatStarterCache>;
    /// What the conversation reads beside the chat: an Explorer thread's
    /// folder, with the open file `focus` names checked against it, or a
    /// course chat's course; `None` for every other conversation. A binding
    /// that cannot be read is an error, not a plain chat.
    async fn turn_source(
        &self,
        conversation_id: &str,
        focus: &TurnFocus,
        names: Arc<TurnNames>,
    ) -> Result<Option<TurnSource>>;
    /// What a conversation has shown its model, under the names it gave each thing.
    fn kept_names(&self) -> Arc<KeptNames>;
}

/// The writes a conversation can branch with: side threads (tangents), forks,
/// truncation, and the regenerate lift.
#[async_trait]
pub trait ConversationBranches: Send + Sync {
    /// Open a side thread off this conversation.
    async fn create_tangent(
        &self,
        request: crate::features::conversation::tangent_dto::CreateTangentRequestDto,
    ) -> Result<crate::features::conversation::tangent_dto::ConversationTangentDto>;
    /// The side threads of this conversation.
    async fn list_tangents(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<crate::features::conversation::tangent_dto::ConversationTangentDto>>;
    /// Deep-copy a side thread into a standalone top-level conversation while
    /// leaving the original tangent intact on its parent thread. Returns the
    /// new conversation's id.
    async fn promote_tangent(&self, conversation_id: &str) -> Result<String>;
    /// Open a side thread about a range of code, off the thread it was asked in.
    async fn create_code_tangent(
        &self,
        parent_conversation_id: &str,
        anchor: &crate::features::conversation::code_tangent::CodeAnchor,
    ) -> Result<crate::features::conversation::tangent_dto::ConversationTangentDto>;
    /// The side threads about one file of a repository.
    async fn list_code_tangents(
        &self,
        root: &str,
        path: &str,
    ) -> Result<Vec<crate::features::conversation::tangent_dto::ConversationTangentDto>>;
    /// How many side threads each file of a repository has, without reading them.
    async fn code_tangent_summaries(
        &self,
        root: &str,
    ) -> Result<Vec<crate::features::conversation::tangent_dto::CodeTangentSummaryDto>>;
    /// A fresh conversation in the same space whose only message stands in
    /// for the summarized old thread.
    async fn create_continuation(
        &self,
        conversation_id: &str,
        new_id: &str,
        new_title: &str,
        summary: &str,
        metadata: &str,
    ) -> Result<()>;
    /// A conversation by id, or `None` when it is gone.
    async fn find_by_id(
        &self,
        id: &str,
    ) -> Result<Option<lattice_core::domain::conversation::Conversation>>;
    /// The conversation as the client sees it.
    async fn project_conversation(
        &self,
        conversation: &lattice_core::domain::conversation::Conversation,
    ) -> Result<crate::features::conversation::dto::ConversationDto>;
    /// Drop everything after `message_id` (or inclusive of it).
    async fn truncate_after(
        &self,
        conversation_id: &str,
        message_id: &str,
        inclusive: bool,
    ) -> Result<u64>;
    /// Every message in the thread, in order.
    async fn get_messages(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<lattice_core::domain::conversation::ConversationMessage>>;
    /// A branch of the conversation, up to an optional message.
    async fn fork(
        &self,
        conversation_id: &str,
        up_to_message_id: Option<&str>,
        new_id: &str,
        new_title: &str,
    ) -> Result<(String, u32)>;
    /// Lift the last user turn off the thread so a regenerate can answer it
    /// again.
    async fn take_last_user_turn(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, i64, Option<String>)>>;
    /// A message with an explicit status, for the failed-question restore.
    async fn add_message_with_status(
        &self,
        conversation_id: &str,
        role: lattice_core::domain::conversation::MessageRole,
        content: &str,
        tokens: i64,
        metadata: Option<&str>,
        status: &str,
    ) -> Result<lattice_core::domain::conversation::ConversationMessage>;
}

/// The reads and writes the corpus-derived chat-starter workflow needs: the
/// space's document scope and the fingerprint cache with its aggregate reads.
#[async_trait]
pub trait ChatStarterCache: Send + Sync {
    /// The documents this space can see — the only ones questions may be about.
    async fn space_document_scope(&self, space_id: &str) -> Result<HashSet<String>>;
    /// The cached `(starters_json, created_at)` for a fingerprint, if any.
    async fn get(&self, fingerprint: &str) -> Result<Option<(String, String)>>;
    /// Upsert one fingerprint's starters.
    async fn put(&self, fingerprint: &str, starters_json: &str, created_at: &str) -> Result<()>;
    /// Keep only the newest `keep` rows.
    async fn prune(&self, keep: i64) -> Result<()>;
    /// `(file_type, count)` over `allowed_ids`, most common first.
    async fn type_mix(&self, allowed_ids: &HashSet<String>) -> Result<Vec<(String, i64)>>;
    /// Every document title in `allowed_ids`, newest first.
    async fn recent_titles(&self, allowed_ids: &HashSet<String>) -> Result<Vec<String>>;
    /// Newest `indexed_at` in `allowed_ids`, or an empty string when there is none.
    async fn latest_indexed_at(&self, allowed_ids: &HashSet<String>) -> Result<String>;
}

/// A journal page exactly as stored, before its archived citations are
/// recovered. The synthesis chooses pages on `title` and `content` alone; the
/// row goes back to [`SynthesisEntries::hydrate_note`] unchanged, so a page it
/// passes over is never parsed or written.
#[derive(Debug, Clone)]
pub struct StoredJournalPage {
    pub revision: i64,
    pub id: String,
    pub title: String,
    pub journal_id: Option<String>,
    pub content: String,
    pub linked_document_ids: String,
    pub linked_conversation_ids: String,
    pub highlights_json: String,
    pub sticky_notes_json: String,
    pub conversation_snapshots_json: String,
    pub sources_json: String,
    pub created_at: String,
    pub updated_at: String,
}

/// The entries a "week" journal synthesis reads beyond conversations: the
/// saved passages and journal pages it combines, as the app stores them.
#[async_trait]
pub trait SynthesisEntries: Send + Sync {
    /// Passages saved since `cutoff`, newest first.
    async fn references_created_since(
        &self,
        cutoff: &str,
    ) -> Result<Vec<lattice_core::application::contracts::references::PassageReferenceRecord>>;
    /// Journal pages updated between `start_date` and `end_date`, as stored.
    async fn notes_in_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<StoredJournalPage>>;
    /// One page the synthesis chose, with its archived citations recovered.
    /// Recovery persists what it finds, so this may write the page back.
    async fn hydrate_note(
        &self,
        page: StoredJournalPage,
    ) -> Result<lattice_core::application::contracts::notes::WorkspaceNoteDto>;
}

/// The tools a model may call: what is registered, and running one.
#[async_trait]
pub trait ChatTools: Send + Sync {
    fn list_tools(&self) -> Vec<ToolDefinition>;
    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult>;
    fn record_call(&self, _name: &str) {}
}

/// Reads a web page live, under the network policy every read obeys.
#[async_trait]
pub trait PageReader: Send + Sync {
    async fn read_page(&self, url: &str) -> Result<FetchUrlContentOutput>;
}

#[async_trait]
pub trait ChatRetrieval: Send + Sync {
    fn tools(&self) -> Arc<dyn ChatTools>;
    fn library_search(
        &self,
    ) -> Arc<dyn lattice_core::application::ports::hybrid_search::HybridSearchTrait>;
    fn page_reader(&self) -> Arc<dyn PageReader>;
    async fn summary_search(
        &self,
    ) -> Option<Arc<dyn lattice_core::application::ports::summary_search::SummarySearchPort>>;
    /// What the corpus planner's servers have shown about their real
    /// windows, learned across every turn this runtime runs — and never
    /// shared with a test's runtime.
    fn planner_health(&self) -> Arc<crate::features::conversation::chat::retrieval::PlannerHealth>;
    /// The turn's query interpreter, on `llm` and stopped by `cancel`: built
    /// for one turn with that turn's token, never kept across turns.
    fn query_interpreter(
        &self,
        llm: Arc<dyn LLMPort>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Arc<dyn lattice_core::application::ports::query_interpreter::QueryInterpreter>;
}

#[async_trait]
pub trait ChatPolicy: Send + Sync {
    async fn settings(&self) -> Result<SettingsDto>;
    async fn validate_message(&self, message: &str) -> Result<String>;
    async fn create_conversation(
        &self,
        request: crate::features::conversation::dto::CreateConversationRequestDto,
    ) -> Result<crate::features::conversation::dto::CreateConversationResponseDto>;
    /// `llm` is the model the turn is pinned to: the summary has to fit the
    /// prompt of the model that carries it. `cancel` is the turn's stop
    /// button: the user is waiting on this compaction, so stopping the turn
    /// stops it too.
    async fn compact_for_turn(
        &self,
        id: &str,
        llm: Arc<dyn LLMPort>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<()>;
    /// `summary_refold` is the turn's plan asking for the working summary to
    /// be refolded; consolidation leaves the summary alone without it.
    fn consolidate_after_turn(
        &self,
        id: String,
        summary_refold: Option<lattice_core::domain::conversation::memory::SummaryRefold>,
    );
    /// Remove a conversation and everything it owns — its in-flight turn, its
    /// attachments, its messages.
    async fn delete_conversation(&self, conversation_id: &str) -> Result<()>;
}

/// Where work that outlives a request runs: a deep research turn is a job.
pub trait ChatJobs: Send + Sync {
    fn jobs(&self) -> Arc<lattice_core::shared::runtime::jobs::JobRuntime>;
    /// The process-wide map of commands waiting on their research turns, so
    /// the job that runs a turn answers the command that sent it — and a test
    /// process never answers the app's commands.
    fn research_waiters(&self) -> Arc<crate::features::conversation::chat::ResearchWaiters>;
    /// The app's background scope: work a turn leaves running after it
    /// answers — memory indexing, consolidation, the grounding check — runs
    /// in it, so shutdown stops and joins it.
    fn background(&self) -> Arc<lattice_core::shared::runtime::background::BackgroundTasks>;
}

/// The stop button: the process-wide registry of in-flight turns, so a stop
/// press reaches the same map the turn it targets registered with — and a test
/// process never shares armed cancellations with the app.
pub trait ChatCancellation: Send + Sync {
    fn turn_cancellation(
        &self,
    ) -> Arc<crate::features::conversation::chat::cancellation::TurnCancellationRegistry>;
}

pub trait ChatRuntime:
    ChatModels
    + ChatStorage
    + ChatRetrieval
    + ChatPolicy
    + ChatJobs
    + SynthesisEntries
    + ChatCancellation
{
    fn share(&self) -> Arc<dyn ChatRuntime>;
}
