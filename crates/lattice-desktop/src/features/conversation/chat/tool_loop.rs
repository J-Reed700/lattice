mod call_labels;
mod calls;
mod choosing;
mod clock;
mod document_evidence;
mod document_progress;
mod emitter;
mod final_round;
mod generation;
mod image_pick;
mod images;
mod limits;
#[cfg(test)]
mod loop_tests;
mod reply;
mod research_notes;
mod room;
mod run;
mod scoped_document_tools;
mod stagnation;
mod tool_sources;
mod written_calls;

use crate::features::conversation::chat::ports::ChatRuntime;
use lattice_core::application::contracts::settings::ToolOutputSettingsDto;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::ports::llm_port::{CompletionInput, CompletionRequest};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::legacy;
use lattice_core::application::services::model_contract::reply::{
    self as model_reply, Markers, Piece, Place,
};
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use std::time::Instant;

use super::fetch_memory::FetchMemory;
use super::turn::Rounds;
#[cfg(test)]
use super::turn_record::TurnStepKind;
#[cfg(test)]
use super::ChatStreamEventDto;
use super::{ChatEventSink, ChatTurn};
use emitter::StreamEmitter;
use lattice_core::application::services::harness::observation_masking::ObservationMasker;
use lattice_core::application::services::harness::turn_work_summary::TurnWorkSummary;
use lattice_core::application::services::tool_handles::{picture_line, Picture};
use room::{chars_in_flight, tool_result_allowance, window_has_room_for_a_result};

#[derive(Debug, Serialize, Deserialize, Clone, Default, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ToolLoopTimingMetrics {
    pub total_ms: u64,
    pub iterations: u32,
    pub llm_stream_ms: u64,
    pub tool_execution_ms: u64,
    pub tool_call_count: u32,
    pub tool_success_count: u32,
    pub tool_failure_count: u32,
}

#[derive(Debug)]
pub struct ToolLoopOutcome {
    pub response: String,
    pub timings: ToolLoopTimingMetrics,
    /// Prompt and completion tokens as the provider reported them for the answering
    /// round; `None` when it reported none (absent is not zero).
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// Compact cross-turn working-state summary of tool calls made in this
    /// turn, persisted so a follow-up `"continue"` retains working state.
    pub work_summary: Option<TurnWorkSummary>,
}

/// The request the turn assembled, as the loop sends its first round.
pub(super) struct LoopRequest<'a> {
    /// Policy, memory or history, and the turn's prompt, already planned
    /// against the window by the context assembler.
    pub(super) input: Vec<CompletionInput>,
    /// The folder tools are only here in an Explorer turn.
    pub(super) tools: Option<&'a [ToolDefinition]>,
    /// The generation reservation the plan made. Sent with every round so the
    /// provider holds exactly that back.
    pub(super) max_output_tokens: usize,
    /// What the request may occupy, in tokens, as tool results grow it.
    pub(super) input_budget: usize,
    /// One deadline for the whole turn: tool rounds and provider retries share it.
    pub(super) time_budget: Duration,
    /// Model rounds this turn may spend; see [`max_tool_rounds`].
    pub(super) max_tool_rounds: usize,
    /// A research turn saves every round it finishes here, and a resumed one
    /// starts after the last it saved.
    pub(super) research: Option<Rounds<'a>>,
}

/// One call the model asked for this round.
struct RequestedCall {
    id: String,
    name: String,
    arguments: serde_json::Value,
}

#[cfg(test)]
pub(super) async fn run_agentic_tool_loop(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    sink: &ChatEventSink,
    request: LoopRequest<'_>,
    tool_output_settings: &ToolOutputSettingsDto,
    sources: &mut Vec<SourceDto>,
    retrieval_trace: &mut Option<super::RetrievalTraceDto>,
    pages_already_read: FetchMemory,
    source: Option<&super::TurnSource>,
) -> Result<ToolLoopOutcome> {
    let mut unused_partial = None;
    run_agentic_tool_loop_with_partial(
        container,
        turn,
        sink,
        request,
        tool_output_settings,
        sources,
        retrieval_trace,
        pages_already_read,
        source,
        &mut unused_partial,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_agentic_tool_loop_with_partial(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    sink: &ChatEventSink,
    request: LoopRequest<'_>,
    tool_output_settings: &ToolOutputSettingsDto,
    sources: &mut Vec<SourceDto>,
    retrieval_trace: &mut Option<super::RetrievalTraceDto>,
    pages_already_read: FetchMemory,
    // The folder of an Explorer conversation; `None` for every other turn. The
    // folder tools are only in `request.tools` when this is set.
    source: Option<&super::TurnSource>,
    partial_out: &mut Option<String>,
) -> Result<ToolLoopOutcome> {
    use lattice_core::application::ports::llm_port::InferencePriority;

    let ChatTurn {
        conv_service,
        conversation_id: conv_id,
        request_id,
        message: question,
        llm,
        highlight_terms,
        focus,
        recorder,
        names,
        ..
    } = turn;
    let LoopRequest {
        mut input,
        tools: tools_ref,
        max_output_tokens,
        input_budget,
        time_budget,
        max_tool_rounds,
        research,
    } = request;
    let max_tool_rounds = max_tool_rounds.max(1);
    let (journal, start) = match research {
        Some(Rounds { journal, start }) => (Some(journal), start),
        None => (None, None),
    };
    // What the rounds add after the planned request is what a research turn
    // saves; a resumed one sends its saved rounds after the request again.
    let planned_len = input.len();
    let mut timings = ToolLoopTimingMetrics::default();
    let mut queries = Vec::new();
    let mut fetched = Vec::new();
    // The last round always answers, so a resumed turn has at least that one.
    let mut first_round = 0;
    if let Some(start) = start {
        input.extend(start.transcript);
        queries = start.queries;
        fetched = start.fetched;
        timings = start.timings;
        first_round = start.rounds.min(max_tool_rounds - 1);
    }
    let spent = Duration::from_millis(
        timings
            .llm_stream_ms
            .saturating_add(timings.tool_execution_ms),
    );
    // One deadline for the whole turn: tool rounds, condensing and provider
    // retries share it, and a resumed turn has only what its saved rounds left.
    let clock = clock::TurnClock::new(time_budget, spent);

    let tool_loop_start = Instant::now();

    tracing::info!(
        conversation_id = conv_id,
        "chat_with_conversation: tool loop begin"
    );

    // Owns the terminal `done` event via Drop, so no error path can leave the
    // UI generating forever.
    let mut emitter = StreamEmitter::new(
        sink,
        conv_id,
        request_id,
        std::sync::Arc::clone(names),
        super::reply_text::markers(source).of::<Picture>(Place::OwnLine),
    );

    // The stop button as a token: every round's request carries it, so Stop
    // dequeues or aborts a request at once rather than at the next poll.
    let turn_cancel = container.turn_cancellation().turn_token(request_id);
    // Background work waits for the turn rather than evicting its prompt between rounds.
    let _held = llm.hold_cache(conv_id);
    let native_request = legacy::completion(legacy::Completion {
        // Someone is watching this turn; it goes ahead of background work and
        // may take the slot kept free for interactive requests.
        priority: InferencePriority::Interactive,
        cancel: Some(turn_cancel.clone()),
        // Every round of a conversation shares its prefix with the last one.
        cache_key: Some(conv_id.to_string()),
        input,
        tools: tools_ref.unwrap_or(&[]).to_vec(),
        // The turn record can reveal provider-supplied reasoning on demand.
        // Providers that expose none simply leave the disclosure absent.
        include_reasoning: true,
        // Enforce the reserved output room, or the model could overrun the window the
        // prompt was measured against.
        max_output_tokens: Some(u32::try_from(max_output_tokens).unwrap_or(u32::MAX))
            .filter(|budget| *budget > 0),
        ..Default::default()
    });
    // Whether the user lets the answer think. A round that can still call a
    // tool never does (see `ThinkingMode`).
    let answer_thinking = container
        .settings()
        .await
        .map(|settings| settings.llm.answer_thinking)
        .unwrap_or(false);
    let window = room::Window::new(input_budget, llm.chars_per_token());
    // The schemas ride along with every round and take room like any message.
    let tool_schema_chars = tools_ref.map_or(0, |tools| tool_schema_text(tools).chars().count());
    let calls = calls::ToolCalls::new(
        calls::CallScope {
            container,
            conv_service,
            conv_id,
            request_id,
            sink,
            tools: tools_ref,
            highlight_terms,
            tool_output_settings,
            focus,
            source,
            recorder,
            history: container
                .chat_records()
                .with_recall_embedding(container.get_or_load_embedding().await.ok()),
            cancel: &turn_cancel,
            clock: &clock,
            window_chars: window.chars(),
            tool_schema_chars,
            llm,
            question,
            names,
        },
        // Pages are remembered for the whole turn, which started before this loop:
        // retrieval has usually opened the top results already.
        pages_already_read,
        queries,
        fetched,
        sources,
    );
    let loop_result = run::LoopRun {
        native_request,
        calls,
        window,
        timings,
        forced: None,
        stagnation: stagnation::StagnationGuard::default(),
        observation_masker: ObservationMasker::default(),
        condensed: 0,
        successful_condenses: 0,
        iteration: first_round,
        asked_again_for_nothing: false,
        planned_len,
        max_tool_rounds,
        tool_schema_chars,
        answer_thinking,
        tools: tools_ref,
        llm,
        recorder,
        names,
        conv_id,
        request_id,
        journal,
        started: tool_loop_start,
        emitter: &emitter,
        clock: &clock,
        cancel: &turn_cancel,
        sources,
        retrieval_trace,
    }
    .run()
    .await;

    match loop_result {
        Ok(outcome) => {
            emitter.done();
            Ok(outcome)
        }
        Err(error) => {
            if super::cancellation::is_cancellation(&error) {
                *partial_out = emitter.finish_cancelled();
            } else {
                emitter.done();
            }
            Err(error)
        }
    }
}

/// Model rounds a turn may spend on tool calls, the last kept for the answer.
/// Deep research and Explorer walks read many sources or files a few per round,
/// so they get more.
pub(super) fn max_tool_rounds(deep_research: bool, source_rounds: Option<usize>) -> usize {
    if deep_research {
        12
    } else {
        source_rounds.unwrap_or(5)
    }
}

/// Appended where the last round's answer stopped to write a tool call it
/// could not make, when the rounds ran out. One sentence, so the grounding
/// check can know it whole.
pub(in crate::features::conversation::chat) const OUT_OF_ROUNDS_NOTE: &str =
    "\n\n_(Stopped here: the model used every tool round this turn allows before it finished — say \"continue\" to let it keep going.)_";

/// The same, when the window had no room for another result. It points to a
/// larger window, not "continue": the next turn plans the same window, and
/// what filled this one may fill it again.
pub(in crate::features::conversation::chat) const WINDOW_FULL_NOTE: &str =
    "\n\n_(Stopped here: the context window filled before the model finished — a larger context window in Settings gives it room to read more.)_";

/// The same, when the turn's deadline passed. "Continue" starts a new turn
/// with a deadline of its own.
pub(in crate::features::conversation::chat) const OUT_OF_TIME_NOTE: &str =
    "\n\n_(Stopped here: the turn ran out of time before the model finished — say \"continue\" to let it keep going.)_";

/// The same, when the model kept making a call that brought back the same
/// result.
pub(in crate::features::conversation::chat) const REPEATED_CALLS_NOTE: &str =
    "\n\n_(Stopped here: the model kept repeating a tool call that brought back the same result — rewording the question or saying \"continue\" may help.)_";

/// The tool definitions as the provider receives them, for budgeting: the
/// JSON `parameters` of each tool are sent and read like any other prompt text.
pub(super) fn tool_schema_text(
    tools: &[lattice_core::application::ports::ToolDefinition],
) -> String {
    lattice_core::application::ports::llm_port::tool_specs(tools).to_string()
}

/// The conversation a round's request carries, to add to or trim.
fn request_input(request: &mut CompletionRequest) -> &mut Vec<CompletionInput> {
    legacy::says(request).input
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Appended to an answer the model stopped writing at its output limit. The
/// grounding check knows it by this text: it is the app's line, not a claim.
pub(in crate::features::conversation::chat) const CUT_SHORT_NOTE: &str =
    "\n\n_(The answer was cut short: the model reached its output limit.)_";

/// Appended to an answer a safety classifier stopped, which can be a mistake:
/// what came before the stop is all there is of it. The grounding check knows
/// it by this text.
pub(in crate::features::conversation::chat) const DECLINED_NOTE: &str = "\n\n_(The answer was cut short: the model's safety filter stopped it. That can be a mistake, so asking again or rewording may help.)_";

/// Whether a round's answer stopped at the output limit, or an error when the
/// round has nothing worth keeping: a cut-short answer is kept, but a cut-short
/// tool round's calls are truncated.
fn answer_was_cut_short(finish_reason: &str, text: &str, has_tool_calls: bool) -> Result<bool> {
    let cut_short = matches!(finish_reason, "incomplete" | "max_tokens" | "length");
    if finish_reason == "failed" || (cut_short && (text.trim().is_empty() || has_tool_calls)) {
        return Err(AppError::InvalidState(format!(
            "Model stopped before completion: {finish_reason}"
        )));
    }
    Ok(cut_short)
}

/// What one generation round came to. A round that only called tools reads as
/// looking something up, not as "0 words".
fn round_result_line(response_text: &str, tool_calls: usize) -> String {
    let words = response_text.split_whitespace().count();
    match (words, tool_calls) {
        (0, 0) => "nothing".to_string(),
        (0, 1) => "1 tool call".to_string(),
        (0, calls) => format!("{calls} tool calls"),
        (words, 0) => format!("{words} words"),
        (words, 1) => format!("{words} words and 1 tool call"),
        (words, calls) => format!("{words} words and {calls} tool calls"),
    }
}

/// The reply with each picture of this request written as the app's image line.
fn with_pictures(names: &TurnNames, request_id: &str, text: &str) -> String {
    let markers = Markers::new().of::<Picture>(Place::OwnLine);
    names
        .with(|scope| model_reply::split(scope, markers, text))
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(text) => text,
            Piece::Reference(reference) => picture_line(&reference, request_id)
                .unwrap_or_else(|| model_reply::written(&[Piece::Reference(reference)])),
        })
        .collect()
}

#[cfg(test)]
mod tests;
