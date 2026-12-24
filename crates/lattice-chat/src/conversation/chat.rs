//! Conversation chat: the `chat_with_conversation` command and its turn
//! orchestration. Desktop transport, wire contracts, routing policy and the
//! turn itself live in submodules.

use self::intent::{IntentClassifier, TurnIntent};
use self::router::{RouterAction, RouterInput, RouterService};
use crate::conversation::chat::ports::ChatRuntime;
use crate::conversation::dto::CreateConversationRequestDto;
use lattice_core::application::contracts::settings::{CustomToolSettingsDto, RouterSettingsDto};
use lattice_core::application::services::conversation_context::build_conversation_context;
use lattice_core::domain::qa::hyde::QueryType;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::text::extract_highlight_terms;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

pub mod ports;

/// Transport-independent delivery of a typed chat event.
pub type ChatEventSink = Arc<dyn Fn(ChatStreamEventDto) -> Result<()> + Send + Sync>;

mod attachments;
// Public so the desktop composition root can own the one turn-cancellation
// registry and hand it to every turn through the chat runtime.
pub mod cancellation;
mod document_text;
mod fetch_memory;
mod focus;
// Public so the shipped-path evaluation can drive the desktop's own turn.
pub mod headless;
mod prior_evidence;
pub mod replay;
pub mod reply_support;
// Public so the claim-checker evaluation can build the reply it checks.
pub mod reply_text;
// Public so the no-tools retrieval path and the turn's tool-selection wiring can
// reach it without this module re-exporting its whole surface.
pub mod history_tools;
pub mod intent;
pub mod memory_context;
mod persistence;
pub use persistence::index_memory_note;
pub mod prompting;
pub mod source_snapshots;
pub mod transcript;
// Public so the retrieval evaluation harness can reuse the pipeline's own
// sufficiency judgement instead of reimplementing it.
mod research_job;
pub mod retrieval;
pub mod router;
mod scope;
#[cfg(any(test, feature = "test-support"))]
pub use research_job::saved_by_a_turn;
pub use research_job::{
    job_config as research_job_config, resumable_question_ids as resumable_research_questions,
    resumable_request_ids as resumable_research_requests, DeepResearchJob, ResearchWaiters,
    DEEP_RESEARCH,
};
mod tool_loop;
pub mod turn_record;
// Public so the claim-checker evaluation harness measures the verifier that
// ships instead of a copy of its rules.
pub mod verification;
mod web_steps;

use self::attachments::{build_turn_attachments, TurnAttachments};

/// How much of an attachment the web-query rewriter is shown. Enough to name
/// the subject, small enough that the utility model stays fast.
const ATTACHMENT_DIGEST_CHARS: usize = 900;
use self::cancellation::TurnCancellationRegistry;
use self::focus::FocusScope;
pub use self::persistence::human_readable_error;
use self::persistence::{
    finalize_successful_turn, mark_user_message_cancelled, mark_user_message_failed_with_reason,
    persist_user_message_pending, FinishedAnswer,
};
use self::prompting::PromptMessageBuilder;
pub use self::retrieval::RetrievalSubTimingMetrics;
use self::retrieval::{
    citation_ids_by_chunk, deduplicate_sources, load_recent_document_metadata,
    RouterDecisionOutcome,
};
use self::scope::ScopeSnapshot;
pub use self::source_snapshots::CapturedSourcesDto;
pub use self::tool_loop::ToolLoopTimingMetrics;
use self::turn_record::TurnRecorder;
pub use self::turn_record::{
    TurnModelDto, TurnRecordDto, TurnRouterDto, TurnStepDto, TurnStepKind, TurnStepState,
    TurnTimingDto, TurnTokensDto,
};
pub use self::verification::VerificationReadyDto;
use self::verification::{pending_metadata, BackgroundVerification};
/// The source a turn reads beside the chat, such as an Explorer folder.
pub type TurnSource = Arc<dyn lattice_core::application::ports::turn_source::TurnSourcePort>;

struct TurnCancellationGuard {
    request_id: String,
    cancellation: Arc<TurnCancellationRegistry>,
}

impl TurnCancellationGuard {
    /// `parent` is the stop of the job running the turn, if one is.
    fn start(
        cancellation: Arc<TurnCancellationRegistry>,
        request_id: String,
        conversation_id: &str,
        parent: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<Self> {
        if !cancellation.begin_turn_within(&request_id, conversation_id, parent) {
            return Err(AppError::InvalidState(
                "A generation with this request ID is already in flight.".to_string(),
            ));
        }
        Ok(Self {
            request_id,
            cancellation,
        })
    }

    /// The token a stop press for this turn fires, handed to every model
    /// request it makes.
    fn turn_token(&self) -> tokio_util::sync::CancellationToken {
        self.cancellation.turn_token(&self.request_id)
    }

    /// Whether a stop press has fired for this turn.
    fn is_cancel_requested(&self) -> bool {
        self.cancellation.is_cancel_requested(&self.request_id)
    }
}

impl Drop for TurnCancellationGuard {
    fn drop(&mut self) {
        self.cancellation.finish_turn(&self.request_id);
    }
}

/// One turn as retrieval, the tool loop and persistence read it: the
/// conversation and request it belongs to, the question, the model answering
/// it, and the focus and recorder every search and tool call goes through.
#[derive(Clone, Copy)]
struct ChatTurn<'a> {
    conv_service: &'a Arc<dyn crate::conversation::ConversationServiceTrait>,
    conversation_id: &'a str,
    request_id: &'a str,
    /// The user's message, validated.
    message: &'a str,
    /// The message as a question that stands alone, when it is a follow-up.
    standalone_question: Option<&'a str>,
    llm: &'a Arc<dyn lattice_core::application::ports::LLMPort>,
    highlight_terms: &'a [String],
    focus: &'a FocusScope,
    /// Highlighted passage this tangent was opened on, when this turn belongs
    /// to a message tangent (or a standalone copy made from one).
    tangent_focus: Option<&'a ports::TangentFocus>,
    recorder: &'a TurnRecorder,
    /// The conversation's scope for this turn: everything the turn shows or reads is named in it.
    names: &'a Arc<lattice_core::application::services::model_contract::kept::TurnNames>,
}

mod dto;
mod prompt_settings;
mod routing;
mod tools;
mod turn;

use dto::{trace_counts, TraceCounts};
pub use dto::{
    ChatResponse, ChatStreamEventDto, ConversationFlowTimingMetrics, ConversationMessage,
    RetrievalTraceDto, ToolPreferences,
};
pub use prompt_settings::normalize_prompt_settings;
use prompt_settings::*;
pub use routing::SearchFlags;
use routing::*;
use tools::*;
pub use turn::run_turn;
pub use turn::MessageAttachments;

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Generation allowance for one turn, shared by tool rounds and provider retries.
/// Deep research reads many sources and reasons for much longer than a reply.
fn generation_time_budget(search_flags: SearchFlags) -> Duration {
    const CHAT: Duration = Duration::from_secs(30 * 60);
    const DEEP_RESEARCH: Duration = Duration::from_secs(2 * 60 * 60);
    if search_flags.deep_research_mode {
        DEEP_RESEARCH
    } else {
        CHAT
    }
}

fn retrieval_subtimings_or_default(
    flow_metrics: &ConversationFlowTimingMetrics,
) -> RetrievalSubTimingMetrics {
    flow_metrics
        .retrieval_subtimings
        .clone()
        .unwrap_or_default()
}

fn generation_subtimings_or_default(
    flow_metrics: &ConversationFlowTimingMetrics,
) -> ToolLoopTimingMetrics {
    flow_metrics
        .generation_subtimings
        .clone()
        .unwrap_or_default()
}

async fn validate_and_guard_chat_request(
    runtime: &dyn ChatRuntime,
    message: &str,
) -> Result<String> {
    runtime.validate_message(message).await
}

/// The named conversation, or a new one titled from the message. A new chat
/// follows the Settings default model, so creating it needs no model.
async fn get_or_create_conversation_id(
    container: &dyn ChatRuntime,
    conversation_id: Option<String>,
    validated_message: &str,
) -> Result<String> {
    match conversation_id {
        Some(id) => Ok(id),
        None => {
            let request = CreateConversationRequestDto {
                title: generate_title(validated_message),
                system_prompt: None,
            };
            let response = container.create_conversation(request).await?;
            Ok(response.conversation.id)
        }
    }
}

/// Derives a conversation title from the user's first message, truncated by
/// characters: slicing bytes panics inside a multi-byte character.
fn generate_title(message: &str) -> String {
    const MAX_CHARS: usize = 50;

    if message.chars().count() <= MAX_CHARS {
        message.to_string()
    } else {
        format!(
            "{}...",
            lattice_core::shared::text::safe_truncate(message, MAX_CHARS)
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
pub async fn run_eval_turn(
    container: &dyn ChatRuntime,
    message: String,
    tool_preferences: Option<ToolPreferences>,
) -> Result<ChatResponse> {
    let sink: ChatEventSink = Arc::new(|_| Ok(()));
    turn::run_turn(
        container,
        None,
        message,
        tool_preferences,
        None,
        None,
        turn::MessageAttachments::default(),
        None,
        sink,
    )
    .await
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_runtime;
#[cfg(test)]
mod tests;
