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
mod research_notes;
mod room;
mod scoped_document_tools;
mod stagnation;
mod tool_sources;
mod written_calls;

use crate::features::conversation::chat::ports::ChatRuntime;
use lattice_core::application::contracts::settings::ToolOutputSettingsDto;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::ports::llm_port::{CompletionInput, ThinkingMode};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::legacy;
use lattice_core::application::services::model_contract::reply::{self, Markers, Piece, Place};
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use std::time::Instant;
use tracing::{info, warn};

use super::fetch_memory::FetchMemory;
use super::turn::{ResearchRound, Rounds};
use super::turn_record::TurnStepKind;
#[cfg(test)]
use super::ChatStreamEventDto;
use super::{ChatEventSink, ChatTurn};
use emitter::StreamEmitter;
use final_round::LastRound;
use lattice_core::application::services::harness::observation_masking::ObservationMasker;
use lattice_core::application::services::harness::turn_work_summary::TurnWorkSummary;
use lattice_core::application::services::tool_handles::{picture_line, Picture};
use room::{chars_in_flight, tool_result_allowance, window_has_room_for_a_result};
use stagnation::{LoopAction, LoopStopReason};
use written_calls::WrittenCalls;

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
    let mut native_request = legacy::completion(legacy::Completion {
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
    let cancellation_error = super::cancellation::cancelled_error;
    // Whether the user lets the answer think. A round that can still call a
    // tool never does (see `ThinkingMode`).
    let answer_thinking = container
        .settings()
        .await
        .map(|settings| settings.llm.answer_thinking)
        .unwrap_or(false);
    let mut window = room::Window::new(input_budget, llm.chars_per_token());
    // The schemas ride along with every round and take room like any message.
    let tool_schema_chars = tools_ref.map_or(0, |tools| tool_schema_text(tools).chars().count());
    let mut calls = calls::ToolCalls::new(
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
    // Why the next round has to answer, when a limit cut the round before it
    // short: the deadline passed, or the prompt no longer fit.
    let mut forced: Option<LastRound> = None;
    let mut stagnation = stagnation::StagnationGuard::default();
    let mut observation_masker = ObservationMasker::default();
    let mut condensed = 0;
    let mut successful_condenses = 0usize;
    let mut iteration = first_round;
    // A reply with nothing in it is asked for once more: Claude's classifiers
    // can stop one after its thinking, and the next may not be.
    let mut asked_again_for_nothing = false;
    // A forced round runs even after the last: the round it stands in for was
    // cut short, not finished.
    let loop_result: Result<ToolLoopOutcome> = async {
    while iteration < max_tool_rounds || forced.is_some() {
        timings.iterations = (iteration + 1) as u32;
        let out_of_rounds = iteration + 1 >= max_tool_rounds;
        // The prompt as the backend counts it, where it counts exactly: the
        // window follows what this turn has read, and a prompt already past
        // it sheds its newest results and answers.
        if iteration > 0 && forced.is_none() && llm.counts_tokens_exactly() {
            let tokens = room::prompt_tokens(llm.as_ref(), &native_request).await;
            window.measured(
                chars_in_flight(native_request.input()) + tool_schema_chars,
                tokens,
            );
            calls.set_window_chars(window.chars());
            if tokens > window.tokens()
                && limits::shed(
                    legacy::says(&mut native_request).input,
                    planned_len,
                    window.chars_in(tokens - window.tokens()),
                    &mut calls,
                )
            {
                stagnation.on_results_masked();
                forced = Some(LastRound::WindowFull);
            }
        }
        // Before judging the window full, condense results that outgrew their
        // share into research notes FIRST (condensation preserves facts and
        // citation labels). Only when condensation's budget is exhausted on a
        // later round does discrete-watermark observation masking activate as
        // a KV-cache-safe fallback; the full-window ending below is the last
        // resort.
        let mut ran_condense_this_round = false;
        if iteration > 0
            && !out_of_rounds
            && forced.is_none()
            && research_notes::should_condense(
                window.chars(),
                native_request.input(),
                planned_len,
                condensed,
            )
        {
            ran_condense_this_round = true;
            condensed += 1;
            let condense_start = Instant::now();
            match research_notes::condense(
                llm.as_ref(),
                &mut native_request,
                planned_len,
                recorder,
                &turn_cancel,
                &clock,
                calls.labels_mut(),
            )
            .await
            {
                Ok(Some(notes)) => {
                    successful_condenses += 1;
                    info!(
                        iteration,
                        chars_before = notes.chars_before,
                        chars_after = notes.chars_after,
                        "Condensed earlier tool results to keep researching"
                    );
                    calls.results_condensed(&notes.result_ids);
                    observation_masker.reset_watermark(planned_len);
                    stagnation.on_condensation();
                }
                Ok(None) => {}
                Err(error) if limits::ran_out(&clock, &turn_cancel) => {
                    warn!(%error, "The turn ran out of time condensing its results; answering from them");
                    forced = Some(LastRound::OutOfTime);
                }
                Err(error) => return Err(error),
            }
            timings.llm_stream_ms = timings
                .llm_stream_ms
                .saturating_add(elapsed_ms(condense_start));
        }
        // Fallback discrete-watermark observation masking: runs ONLY once the
        // condensation budget has been exhausted on earlier rounds so
        // condensation always gets first crack at preserving facts/citations
        // and a refused condensation still reports `WindowFull` cleanly.
        if iteration > 0
            && !out_of_rounds
            && forced.is_none()
            && !ran_condense_this_round
            && successful_condenses >= research_notes::MAX_CONDENSES_PER_TURN
        {
            let in_flight = chars_in_flight(native_request.input()) + tool_schema_chars;
            let masked = observation_masker.mask_oldest_batch(
                legacy::says(&mut native_request).input,
                planned_len,
                window.chars(),
                in_flight,
            );
            if !masked.masked_ids.is_empty() {
                info!(
                    iteration,
                    masked_results = masked.masked_ids.len(),
                    chars_freed = masked.chars_freed,
                    watermark = masked.new_watermark,
                    "Masked aged tool results in a discrete watermark fallback batch"
                );
                calls.results_condensed(&masked.masked_ids);
                stagnation.on_results_masked();
            }
        }
        // A window with no room left for another result is the last round too:
        // calls made now would come back cut to nothing.
        let window_full = iteration > 0
            && !window_has_room_for_a_result(
                window.chars(),
                chars_in_flight(native_request.input()) + tool_schema_chars,
            );
        // A forced round says what forced it. Out of rounds is named before a
        // full window: the last round skips condensing, so its window can
        // look fuller than it would have been.
        let last_round = forced
            .or(out_of_rounds.then_some(LastRound::OutOfRounds))
            .or(window_full.then_some(LastRound::WindowFull));
        // The last round is for answering: a model still calling tools would end the
        // turn with an error and lose what it gathered, so it may call none.
        let interleaved_thinking = llm.supports_interleaved_tool_thinking();
        let answer_only = last_round.filter(|_| tools_ref.is_some_and(|tools| !tools.is_empty()));
        if let Some(last_round) = answer_only {
            info!(
                iteration,
                ?last_round,
                "Last tool round: asking for the answer with calls forbidden"
            );
            // A round asked again after the firmer retry has no tools left to
            // forbid, and a provider refuses a choice that names none. When
            // `answer_thinking` is on for a model that does not support
            // interleaved tool thinking (e.g. Qwen 3.5 per `track-a.md`),
            // withdraw tools so thinking with `tool_choice: none` cannot emit
            // tool calls as text; verified interleaved-thinking models keep
            // tools with `tool_choice: none` so the KV prefix cache stays warm.
            if (answer_thinking && !interleaved_thinking) || native_request.tools().is_empty() {
                final_round::ask_for_answer_without_tools(&mut native_request, last_round);
            } else {
                final_round::ask_for_answer(&mut native_request, last_round);
            }
        }
        native_request.thinking =
            ThinkingMode::for_round(answer_thinking, interleaved_thinking, &native_request);
        if turn_cancel.is_cancelled() {
            return Err(cancellation_error());
        }
        info!(
            iteration = iteration,
            "Starting LLM generation (tool iteration {})", iteration
        );

        // A call written into the text instead of made is never shown: the
        // last round cuts it, and a round that may call runs it.
        let written_calls = match tools_ref.filter(|tools| !tools.is_empty()) {
            None => WrittenCalls::Shown,
            Some(_) if answer_only.is_some() => WrittenCalls::Cut,
            Some(tools) => WrittenCalls::Run(tools),
        };
        let llm_iteration_start = Instant::now();
        // Past the deadline the answering round alone runs on, bounded by
        // Stop and its output limit.
        let deadline = (last_round != Some(LastRound::OutOfTime)).then_some(&clock);
        let sent = chars_in_flight(native_request.input())
            + if native_request.tools().is_empty() {
                0
            } else {
                tool_schema_chars
            };
        let mut round = match generation::generate(
            llm.as_ref(),
            &mut native_request,
            &emitter,
            recorder,
            &turn_cancel,
            deadline,
            generation::thinking_label(iteration),
            written_calls,
        )
        .await
        {
            Ok(round) => round,
            Err(error) => {
                forced = Some(limits::recover(
                    error,
                    last_round,
                    &mut native_request,
                    planned_len,
                    sent,
                    &mut window,
                    &mut calls,
                    &clock,
                    &turn_cancel,
                )?);
                continue;
            }
        };
        // The provider's count of what was sent: the next round's window is
        // judged at this turn's own rate.
        if let Ok(tokens @ 1..) = usize::try_from(round.response.input_tokens) {
            window.measured(sent, tokens);
            calls.set_window_chars(window.chars());
        }
        if let Some(last_round) =
            answer_only.filter(|_| final_round::has_forbidden_calls(&round.response))
        {
            // Forbidding calls does not stop a model emitting native tool_calls
            // (even alongside brief preamble text) or writing them as text.
            // Discard any streamed preamble and retry once without tools so the
            // turn never silently persists a tool-call preamble as a final answer.
            warn!(
                iteration,
                "Model answered the last round with tool calls; asking again without tools"
            );
            emitter.discard_round_partial();
            round
                .step
                .done(Some("tool calls instead of an answer".into()));
            recorder.note(
                TurnStepKind::Retry,
                "Asking again for the answer",
                None,
                Some("the model called tools in the last round".into()),
            );
            final_round::insist_on_answer(&mut native_request, last_round);
            let sent = chars_in_flight(native_request.input());
            round = match generation::generate(
                llm.as_ref(),
                &mut native_request,
                &emitter,
                recorder,
                &turn_cancel,
                deadline,
                "Writing the answer",
                WrittenCalls::Cut,
            )
            .await
            {
                Ok(round) => round,
                Err(error) => {
                    forced = Some(limits::recover(
                        error,
                        Some(last_round),
                        &mut native_request,
                        planned_len,
                        sent,
                        &mut window,
                        &mut calls,
                        &clock,
                        &turn_cancel,
                    )?);
                    continue;
                }
            };
        }
        let generation::Generation {
            mut response,
            step: generate_step,
        } = round;
        if response.text.trim().is_empty() && response.tool_calls.is_empty() {
            if asked_again_for_nothing {
                return Err(if response.finish_reason == "refusal" {
                    AppError::ModelRejected(
                        "The model's safety filter stopped this answer twice. That can be a \
                         mistake, so rewording the question or choosing another model may help."
                            .into(),
                    )
                } else {
                    AppError::InvalidState("Model returned no answer or tool calls".into())
                });
            }
            asked_again_for_nothing = true;
            tracing::warn!(
                finish_reason = %response.finish_reason,
                "The model returned nothing; asking again"
            );
            generate_step.failed(Some("The model returned nothing".into()));
            recorder.note(
                TurnStepKind::Retry,
                "Asking again for the answer",
                None,
                Some("the model returned nothing".into()),
            );
            continue;
        }
        tracing::info!(input_tokens = response.input_tokens, output_tokens = response.output_tokens, finish_reason = %response.finish_reason, "Native LLM completion");
        // The round that produces the answer reports the turn's usage.
        let input_tokens = Some(response.input_tokens);
        let output_tokens = Some(response.output_tokens);
        // The model's turn goes back in the provider's own shape — its
        // tool calls, and any signed or opaque reasoning, included — so
        // the results below answer calls the provider recognises.
        legacy::says(&mut native_request)
            .input
            .append(&mut response.replay);
        let tool_calls = response
            .tool_calls
            .into_iter()
            .filter_map(|call| match call {
                CompletionInput::ToolCall {
                    id,
                    name,
                    arguments,
                } => Some(RequestedCall {
                    id,
                    name,
                    arguments,
                }),
                _ => None,
            })
            .collect::<Vec<_>>();
        let response_text = response.text;
        let dropped_calls = last_round.is_some() && !tool_calls.is_empty();
        let tool_calls = if dropped_calls {
            // Forbidden to call, a model can still call. It is not run: this
            // round's text is the answer.
            warn!(
                ignored_calls = tool_calls.len(),
                "Model called tools in the last round; keeping its text as the answer"
            );
            Vec::new()
        } else {
            tool_calls
        };
        // A call written as text is cut out of the answer, and the answer
        // says why it stops there rather than ending mid-thought for no
        // visible reason.
        let mut response_text = match answer_only.and_then(|last_round| {
            final_round::written_call_start(&response_text).map(|start| (start, last_round))
        }) {
            Some((start, last_round)) => {
                warn!(
                    conversation_id = conv_id,
                    "Model wrote tool calls as text in the last round; cutting them from the answer"
                );
                let kept = response_text[..start].trim_end();
                let note = last_round.note();
                emitter.content(note)?;
                if kept.is_empty() {
                    note.trim_start().to_string()
                } else {
                    format!("{kept}{note}")
                }
            }
            None => response_text,
        };
        // A last round that still emitted forbidden tool calls (whether with
        // empty text or a brief preamble like "Let me inspect the parser.")
        // must never silently persist as a finished answer: append the stop
        // note so the user knows it stopped early and can say "continue".
        if let Some(last_round) = last_round.filter(|_| dropped_calls) {
            let note = last_round.note();
            if response_text.trim().is_empty() {
                let trimmed = note.trim_start();
                emitter.content(trimmed)?;
                response_text = trimmed.to_string();
            } else if !response_text.ends_with(note) {
                emitter.content(note)?;
                response_text.push_str(note);
            }
        }
        timings.llm_stream_ms = timings
            .llm_stream_ms
            .saturating_add(elapsed_ms(llm_iteration_start));
        generate_step.done(Some(round_result_line(&response_text, tool_calls.len())));
        if tool_calls.is_empty() {
            if response_text.trim().is_empty() {
                return Err(AppError::InvalidState("Model returned no answer".into()));
            }
            if let Some(stop) = last_round {
                let stop_label = match stop {
                    LastRound::OutOfRounds => "out_of_rounds",
                    LastRound::WindowFull => "window_full",
                    LastRound::OutOfTime => "out_of_time",
                    LastRound::RepeatedCalls => "repeated_calls",
                    LastRound::ConsecutiveErrors => "consecutive_errors",
                    LastRound::ConsecutiveEmptySearches => "consecutive_empty_searches",
                };
                calls.set_stop_reason(stop_label);
            }
            tracing::info!(
                conversation_id = conv_id,
                response_len = response_text.len(),
                iterations = timings.iterations,
                llm_stream_ms = timings.llm_stream_ms,
                tool_execution_ms = timings.tool_execution_ms,
                tool_call_count = timings.tool_call_count,
                tool_success_count = timings.tool_success_count,
                tool_failure_count = timings.tool_failure_count,
                condensed,
                total_ms = elapsed_ms(tool_loop_start),
                "chat_with_conversation: tool loop complete"
            );
            timings.total_ms = elapsed_ms(tool_loop_start);
            return Ok(ToolLoopOutcome {
                response: with_pictures(names, request_id, &response_text),
                timings,
                input_tokens,
                output_tokens,
                work_summary: calls.take_work_summary(),
            });
        }

        emitter.discard_round_partial();
        // Where this round's results start, for pairing each call with its
        // exact appended ToolResult fingerprint so paginated reads stay progress.
        let results_from = native_request.input().len();
        match calls
            .run_round(
                &tool_calls,
                legacy::says(&mut native_request).input,
                &mut timings,
                sources,
                retrieval_trace,
            )
            .await
        {
            Err(error) => {
                if !limits::ran_out(&clock, &turn_cancel) {
                    return Err(error);
                }
                warn!(%error, "The turn ran out of time running its tools; answering from what they found");
                final_round::answer_open_calls(
                    legacy::says(&mut native_request).input,
                    tool_calls.iter().map(|call| call.id.as_str()),
                    final_round::OUT_OF_TIME_RESULT,
                );
                forced = Some(LastRound::OutOfTime);
            }
            Ok(observations) if forced.is_none() => {
                let appended = native_request
                    .input()
                    .get(results_from..)
                    .unwrap_or_default();
                match stagnation.record_round(&observations, appended) {
                    LoopAction::Continue => {}
                    LoopAction::Steer(notice) => {
                        warn!(
                            conversation_id = conv_id,
                            tool = ?notice.tool,
                            "Tool loop stagnation warning; injecting mid-loop steering hint"
                        );
                        final_round::say_last(
                            legacy::says(&mut native_request).input,
                            &notice.message,
                        );
                    }
                    LoopAction::Stop(reason) => {
                        forced = Some(match reason {
                            LoopStopReason::RepeatedResult { tool, occurrences } => {
                                warn!(
                                    conversation_id = conv_id,
                                    tool = %tool,
                                    occurrences,
                                    "Model repeated a tool call that keeps bringing back the same result; moving to the answering round"
                                );
                                LastRound::RepeatedCalls
                            }
                            LoopStopReason::ConsecutiveErrors { streak } => {
                                warn!(
                                    conversation_id = conv_id,
                                    streak,
                                    "Consecutive tool-error rounds reached limit; transitioning to answering round"
                                );
                                LastRound::ConsecutiveErrors
                            }
                            LoopStopReason::ConsecutiveEmptySearches { streak } => {
                                warn!(
                                    conversation_id = conv_id,
                                    streak,
                                    "Consecutive empty search rounds reached limit; transitioning to answering round"
                                );
                                LastRound::ConsecutiveEmptySearches
                            }
                        });
                    }
                }
            }
            Ok(_) => {}
        }
        names.save().await?;
        if let Some(journal) = journal {
            journal
                .round(&ResearchRound {
                    completed: iteration + 1,
                    transcript: native_request
                        .input()
                        .get(planned_len..)
                        .map(<[CompletionInput]>::to_vec)
                        .unwrap_or_default(),
                    queries: calls.queries.clone(),
                    fetched: calls.fetched.clone(),
                    sources: sources.clone(),
                    retrieval_trace: retrieval_trace.clone(),
                    pages_read: calls.fetch_memory.clone(),
                    steps: recorder.steps(),
                    timings: timings.clone(),
                    elapsed_ms: recorder.elapsed_ms(),
                })
                .await?;
        }
        iteration += 1;
    }

    warn!(
        conversation_id = conv_id,
        iterations = max_tool_rounds,
        llm_stream_ms = timings.llm_stream_ms,
        tool_execution_ms = timings.tool_execution_ms,
        tool_call_count = timings.tool_call_count,
        tool_success_count = timings.tool_success_count,
        tool_failure_count = timings.tool_failure_count,
        total_ms = elapsed_ms(tool_loop_start),
        "Tool calling loop exhausted iterations"
    );
    Err(AppError::Other(
        "Tool calling loop exceeded maximum iterations without producing a final response".into(),
    ))
    }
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

/// The same, when consecutive tool rounds all failed without usable results.
pub(in crate::features::conversation::chat) const CONSECUTIVE_ERRORS_NOTE: &str =
    "\n\n_(Stopped here: recent tool calls kept failing before the model finished — retrying or rewording the question may help.)_";

/// The same, when consecutive search rounds all returned zero matches.
pub(in crate::features::conversation::chat) const CONSECUTIVE_EMPTY_SEARCHES_NOTE: &str =
    "\n\n_(Stopped here: recent searches returned no matching results — broadening or rewording the question may help.)_";

/// The tool definitions as the provider receives them, for budgeting: the
/// JSON `parameters` of each tool are sent and read like any other prompt text.
pub(super) fn tool_schema_text(
    tools: &[lattice_core::application::ports::ToolDefinition],
) -> String {
    lattice_core::application::ports::llm_port::tool_specs(tools).to_string()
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
        .with(|scope| reply::split(scope, markers, text))
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(text) => text,
            Piece::Reference(reference) => picture_line(&reference, request_id)
                .unwrap_or_else(|| reply::written(&[Piece::Reference(reference)])),
        })
        .collect()
}

#[cfg(test)]
mod tests;
