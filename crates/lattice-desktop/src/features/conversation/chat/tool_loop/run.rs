//! The rounds of a turn: room made in the window, the model asked, and what it
//! asked for run.

use super::calls::ToolCalls;
use super::clock::TurnClock;
use super::emitter::StreamEmitter;
use super::final_round::{self, LastRound};
use super::generation::{self, Generation};
use super::reply::{self, Ending, Reply};
use super::room::{self, Window};
use super::stagnation::{LoopAction, LoopStopReason, StagnationGuard};
use super::written_calls::WrittenCalls;
use super::{
    chars_in_flight, elapsed_ms, limits, research_notes, round_result_line,
    window_has_room_for_a_result, with_pictures, RequestedCall, ToolLoopOutcome,
    ToolLoopTimingMetrics,
};
use crate::features::conversation::chat::cancellation::cancelled_error;
use crate::features::conversation::chat::turn::{ResearchJournal, ResearchRound};
use crate::features::conversation::chat::turn_record::{StepGuard, TurnRecorder, TurnStepKind};
use crate::features::conversation::chat::RetrievalTraceDto;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::ports::llm_port::{CompletionInput, ThinkingMode};
use lattice_core::application::ports::{LLMPort, ToolDefinition};
use lattice_core::application::services::harness::observation_masking::ObservationMasker;
use lattice_core::application::services::model_contract::conversation::Conversation;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::shared::error::{AppError, Result};
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// What the rounds of one turn change, and what they read.
pub(super) struct LoopRun<'a> {
    pub(super) conversation: Conversation,
    pub(super) calls: ToolCalls<'a>,
    pub(super) window: Window,
    pub(super) timings: ToolLoopTimingMetrics,
    /// Why the next round has to answer, when a limit cut the round before it
    /// short: the deadline passed, or the prompt no longer fit.
    pub(super) forced: Option<LastRound>,
    pub(super) stagnation: StagnationGuard,
    pub(super) observation_masker: ObservationMasker,
    pub(super) condensed: usize,
    pub(super) successful_condenses: usize,
    pub(super) iteration: usize,
    /// A reply with nothing in it is asked for once more: Claude's classifiers
    /// can stop one after its thinking, and the next may not be.
    pub(super) asked_again_for_nothing: bool,
    pub(super) planned_len: usize,
    pub(super) max_tool_rounds: usize,
    pub(super) tool_schema_chars: usize,
    pub(super) answer_thinking: bool,
    pub(super) tools: Option<&'a [ToolDefinition]>,
    pub(super) llm: &'a Arc<dyn LLMPort>,
    pub(super) recorder: &'a TurnRecorder,
    pub(super) names: &'a Arc<TurnNames>,
    pub(super) conv_id: &'a str,
    pub(super) request_id: &'a str,
    pub(super) journal: Option<&'a dyn ResearchJournal>,
    pub(super) started: Instant,
    pub(super) emitter: &'a StreamEmitter<'a>,
    pub(super) clock: &'a TurnClock,
    pub(super) cancel: &'a CancellationToken,
    pub(super) sources: &'a mut Vec<SourceDto>,
    pub(super) retrieval_trace: &'a mut Option<RetrievalTraceDto>,
}

/// What one generation of a round is sent with.
struct Attempt<'a> {
    last_round: Option<LastRound>,
    deadline: Option<&'a TurnClock>,
    sent: usize,
    label: &'static str,
    written_calls: WrittenCalls<'a>,
}

impl<'a> LoopRun<'a> {
    pub(super) async fn run(mut self) -> Result<ToolLoopOutcome> {
        // A forced round runs even after the last: the round it stands in for was
        // cut short, not finished.
        while self.iteration < self.max_tool_rounds || self.forced.is_some() {
            self.timings.iterations = (self.iteration + 1) as u32;
            let out_of_rounds = self.iteration + 1 >= self.max_tool_rounds;
            self.make_room(out_of_rounds).await?;
            let last_round = self.last_round(out_of_rounds);
            let ending = self.prepare_request(last_round);
            if self.cancel.is_cancelled() {
                return Err(cancelled_error());
            }
            info!(
                iteration = self.iteration,
                "Starting LLM generation (tool iteration {})", self.iteration
            );
            let llm_iteration_start = Instant::now();
            let Some(round) = self.ask(ending).await? else {
                continue;
            };
            let Some(Generation { response, step }) = self.unless_empty(round)? else {
                continue;
            };
            let reply = reply::settle(
                response,
                ending,
                self.conversation.transcript_mut(),
                self.emitter,
                self.conv_id,
            )?;
            self.timings.llm_stream_ms = self
                .timings
                .llm_stream_ms
                .saturating_add(elapsed_ms(llm_iteration_start));
            step.done(Some(round_result_line(&reply.text, reply.tool_calls.len())));
            if reply.tool_calls.is_empty() {
                return self.finish(reply, ending.last_round);
            }
            self.run_tools(&reply.tool_calls).await?;
            self.save_round().await?;
            self.iteration += 1;
        }
        Err(self.out_of_iterations())
    }

    async fn make_room(&mut self, out_of_rounds: bool) -> Result<()> {
        self.shed_past_window().await;
        let ran_condense_this_round = self.condense_results(out_of_rounds).await?;
        self.mask_aged_results(out_of_rounds, ran_condense_this_round);
        Ok(())
    }

    async fn shed_past_window(&mut self) {
        // The prompt as the backend counts it, where it counts exactly: the
        // window follows what this turn has read, and a prompt already past
        // it sheds its newest results and answers.
        if self.iteration > 0 && self.forced.is_none() && self.llm.counts_tokens_exactly() {
            let tokens = room::prompt_tokens(self.llm.as_ref(), &self.conversation).await;
            self.window.measured(
                chars_in_flight(self.conversation.input()) + self.tool_schema_chars,
                tokens,
            );
            self.calls.set_window_chars(self.window.chars());
            if tokens > self.window.tokens() {
                if let Some(shed_ids) = limits::shed(
                    self.conversation.transcript_mut(),
                    self.planned_len,
                    self.window.chars_in(tokens - self.window.tokens()),
                    &mut self.calls,
                ) {
                    self.stagnation.on_results_masked(&shed_ids);
                    self.forced = Some(LastRound::WindowFull);
                }
            }
        }
    }

    /// Whether condensing was attempted, however it ended.
    async fn condense_results(&mut self, out_of_rounds: bool) -> Result<bool> {
        // Before judging the window full, condense results that outgrew their
        // share into research notes FIRST (condensation preserves facts and
        // citation labels). Only when condensation's budget is exhausted on a
        // later round does discrete-watermark observation masking activate as
        // a KV-cache-safe fallback; the full-window ending below is the last
        // resort.
        let due = self.iteration > 0
            && !out_of_rounds
            && self.forced.is_none()
            && research_notes::should_condense(
                self.window.chars(),
                self.conversation.input(),
                self.planned_len,
                self.condensed,
            );
        if !due {
            return Ok(false);
        }
        self.condensed += 1;
        let condense_start = Instant::now();
        match research_notes::condense(
            self.llm.as_ref(),
            &mut self.conversation,
            self.planned_len,
            self.recorder,
            self.cancel,
            self.clock,
            self.calls.labels_mut(),
        )
        .await
        {
            Ok(Some(notes)) => {
                self.successful_condenses += 1;
                info!(
                    iteration = self.iteration,
                    chars_before = notes.chars_before,
                    chars_after = notes.chars_after,
                    "Condensed earlier tool results to keep researching"
                );
                self.calls.results_condensed(&notes.result_ids);
                self.observation_masker.reset_watermark(self.planned_len);
                self.stagnation.on_condensation();
            }
            Ok(None) => {}
            Err(error) if limits::ran_out(self.clock, self.cancel) => {
                warn!(%error, "The turn ran out of time condensing its results; answering from them");
                self.forced = Some(LastRound::OutOfTime);
            }
            Err(error) => return Err(error),
        }
        self.timings.llm_stream_ms = self
            .timings
            .llm_stream_ms
            .saturating_add(elapsed_ms(condense_start));
        Ok(true)
    }

    fn mask_aged_results(&mut self, out_of_rounds: bool, ran_condense_this_round: bool) {
        // Fallback discrete-watermark observation masking: runs ONLY once the
        // condensation budget has been exhausted on earlier rounds so
        // condensation always gets first crack at preserving facts/citations
        // and a refused condensation still reports `WindowFull` cleanly.
        if self.iteration > 0
            && !out_of_rounds
            && self.forced.is_none()
            && !ran_condense_this_round
            && self.successful_condenses >= research_notes::MAX_CONDENSES_PER_TURN
        {
            let in_flight = chars_in_flight(self.conversation.input()) + self.tool_schema_chars;
            let masked = self.observation_masker.mask_oldest_batch(
                self.conversation.transcript_mut(),
                self.planned_len,
                self.window.chars(),
                in_flight,
            );
            if !masked.masked_ids.is_empty() {
                info!(
                    iteration = self.iteration,
                    masked_results = masked.masked_ids.len(),
                    chars_freed = masked.chars_freed,
                    watermark = masked.new_watermark,
                    "Masked aged tool results in a discrete watermark fallback batch"
                );
                self.calls.results_condensed(&masked.masked_ids);
                self.stagnation.on_results_masked(&masked.masked_ids);
            }
        }
    }

    /// The limit that makes this round the last, if one does.
    fn last_round(&self, out_of_rounds: bool) -> Option<LastRound> {
        // A window with no room left for another result is the last round too:
        // calls made now would come back cut to nothing.
        let window_full = self.iteration > 0
            && !window_has_room_for_a_result(
                self.window.chars(),
                chars_in_flight(self.conversation.input()) + self.tool_schema_chars,
            );
        // A forced round says what forced it. Out of rounds is named before a
        // full window: the last round skips condensing, so its window can
        // look fuller than it would have been.
        self.forced
            .or(out_of_rounds.then_some(LastRound::OutOfRounds))
            .or(window_full.then_some(LastRound::WindowFull))
    }

    fn prepare_request(&mut self, last_round: Option<LastRound>) -> Ending {
        // The last round is for answering: a model still calling tools would end the
        // turn with an error and lose what it gathered, so it may call none.
        let interleaved_thinking = self.llm.supports_interleaved_tool_thinking();
        let answer_only = last_round.filter(|_| self.tools.is_some_and(|tools| !tools.is_empty()));
        if let Some(last_round) = answer_only {
            info!(
                iteration = self.iteration,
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
            if (self.answer_thinking && !interleaved_thinking)
                || self.conversation.tools().is_empty()
            {
                final_round::ask_for_answer_without_tools(&mut self.conversation, last_round);
            } else {
                final_round::ask_for_answer(&mut self.conversation, last_round);
            }
        }
        let thinking = ThinkingMode::for_round(
            self.answer_thinking,
            interleaved_thinking,
            &self.conversation,
        );
        self.conversation.set_thinking(thinking);
        Ending {
            last_round,
            answer_only,
        }
    }

    /// `None` when a limit cut the round short: the next one has to answer.
    async fn ask(&mut self, ending: Ending) -> Result<Option<Generation<'a>>> {
        // A call written into the text instead of made is never shown: the
        // last round cuts it, and a round that may call runs it.
        let written_calls = match self.tools.filter(|tools| !tools.is_empty()) {
            None => WrittenCalls::Shown,
            Some(_) if ending.answer_only.is_some() => WrittenCalls::Cut,
            Some(tools) => WrittenCalls::Run(tools),
        };
        // Past the deadline the answering round alone runs on, bounded by
        // Stop and its output limit.
        let deadline = (ending.last_round != Some(LastRound::OutOfTime)).then_some(self.clock);
        let sent = chars_in_flight(self.conversation.input())
            + if self.conversation.tools().is_empty() {
                0
            } else {
                self.tool_schema_chars
            };
        let attempt = Attempt {
            last_round: ending.last_round,
            deadline,
            sent,
            label: generation::thinking_label(self.iteration),
            written_calls,
        };
        let Some(round) = self.attempt(attempt).await? else {
            return Ok(None);
        };
        // The provider's count of what was sent: the next round's window is
        // judged at this turn's own rate.
        if let Ok(tokens @ 1..) = usize::try_from(round.response.input_tokens) {
            self.window.measured(sent, tokens);
            self.calls.set_window_chars(self.window.chars());
        }
        match ending
            .answer_only
            .filter(|_| final_round::has_forbidden_calls(&round.response))
        {
            Some(last_round) => self.insist(round.step, last_round, deadline).await,
            None => Ok(Some(round)),
        }
    }

    async fn insist(
        &mut self,
        refused: StepGuard<'a>,
        last_round: LastRound,
        deadline: Option<&'a TurnClock>,
    ) -> Result<Option<Generation<'a>>> {
        // Forbidding calls does not stop a model emitting native tool_calls
        // (even alongside brief preamble text) or writing them as text.
        // Discard any streamed preamble and retry once without tools so the
        // turn never silently persists a tool-call preamble as a final answer.
        warn!(
            iteration = self.iteration,
            "Model answered the last round with tool calls; asking again without tools"
        );
        self.emitter.discard_round_partial();
        refused.done(Some("tool calls instead of an answer".into()));
        self.recorder.note(
            TurnStepKind::Retry,
            "Asking again for the answer",
            None,
            Some("the model called tools in the last round".into()),
        );
        final_round::insist_on_answer(&mut self.conversation, last_round);
        let sent = chars_in_flight(self.conversation.input());
        self.attempt(Attempt {
            last_round: Some(last_round),
            deadline,
            sent,
            label: "Writing the answer",
            written_calls: WrittenCalls::Cut,
        })
        .await
    }

    /// `None` when the generation failed at a limit and left the next round
    /// forced to answer.
    async fn attempt(&mut self, attempt: Attempt<'a>) -> Result<Option<Generation<'a>>> {
        match generation::generate(
            self.llm.as_ref(),
            &mut self.conversation,
            self.emitter,
            self.recorder,
            self.cancel,
            attempt.deadline,
            attempt.label,
            attempt.written_calls,
        )
        .await
        {
            Ok(round) => Ok(Some(round)),
            Err(error) => {
                self.forced = Some(limits::recover(
                    error,
                    attempt.last_round,
                    &mut self.conversation,
                    self.planned_len,
                    attempt.sent,
                    &mut self.window,
                    &mut self.calls,
                    self.clock,
                    self.cancel,
                )?);
                Ok(None)
            }
        }
    }

    /// `None` when the reply held nothing and the round is to be asked again.
    fn unless_empty(&mut self, round: Generation<'a>) -> Result<Option<Generation<'a>>> {
        if !round.response.text.trim().is_empty() || !round.response.tool_calls.is_empty() {
            return Ok(Some(round));
        }
        if self.asked_again_for_nothing {
            return Err(if round.response.finish_reason == "refusal" {
                AppError::ModelRejected(
                    "The model's safety filter stopped this answer twice. That can be a \
                     mistake, so rewording the question or choosing another model may help."
                        .into(),
                )
            } else {
                AppError::InvalidState("Model returned no answer or tool calls".into())
            });
        }
        self.asked_again_for_nothing = true;
        tracing::warn!(
            finish_reason = %round.response.finish_reason,
            "The model returned nothing; asking again"
        );
        round.step.failed(Some("The model returned nothing".into()));
        self.recorder.note(
            TurnStepKind::Retry,
            "Asking again for the answer",
            None,
            Some("the model returned nothing".into()),
        );
        Ok(None)
    }

    fn finish(mut self, reply: Reply, last_round: Option<LastRound>) -> Result<ToolLoopOutcome> {
        if reply.text.trim().is_empty() {
            return Err(AppError::InvalidState("Model returned no answer".into()));
        }
        if let Some(stop) = last_round {
            let stop_label = match stop {
                LastRound::OutOfRounds => "out_of_rounds",
                LastRound::WindowFull => "window_full",
                LastRound::OutOfTime => "out_of_time",
                LastRound::RepeatedCalls => "repeated_calls",
            };
            self.calls.set_stop_reason(stop_label);
        }
        tracing::info!(
            conversation_id = self.conv_id,
            response_len = reply.text.len(),
            iterations = self.timings.iterations,
            llm_stream_ms = self.timings.llm_stream_ms,
            tool_execution_ms = self.timings.tool_execution_ms,
            tool_call_count = self.timings.tool_call_count,
            tool_success_count = self.timings.tool_success_count,
            tool_failure_count = self.timings.tool_failure_count,
            condensed = self.condensed,
            total_ms = elapsed_ms(self.started),
            "chat_with_conversation: tool loop complete"
        );
        self.timings.total_ms = elapsed_ms(self.started);
        Ok(ToolLoopOutcome {
            response: with_pictures(self.names, self.request_id, &reply.text),
            timings: self.timings,
            input_tokens: reply.input_tokens,
            output_tokens: reply.output_tokens,
            work_summary: self.calls.take_work_summary(),
        })
    }

    async fn run_tools(&mut self, tool_calls: &[RequestedCall]) -> Result<()> {
        self.emitter.discard_round_partial();
        // Where this round's results start, for pairing each call with its
        // exact appended ToolResult fingerprint so paginated reads stay progress.
        let round_input = self.conversation.transcript_mut();
        let results_from = round_input.len();
        match self
            .calls
            .run_round(
                tool_calls,
                round_input,
                &mut self.timings,
                self.sources,
                self.retrieval_trace,
            )
            .await
        {
            Err(error) => {
                if !limits::ran_out(self.clock, self.cancel) {
                    return Err(error);
                }
                warn!(%error, "The turn ran out of time running its tools; answering from what they found");
                final_round::answer_open_calls(
                    round_input,
                    tool_calls.iter().map(|call| call.id.as_str()),
                    final_round::OUT_OF_TIME_RESULT,
                );
                self.forced = Some(LastRound::OutOfTime);
            }
            Ok(observations) if self.forced.is_none() => {
                let action = self.stagnation.record_round(
                    &observations,
                    round_input.get(results_from..).unwrap_or_default(),
                );
                self.apply_stagnation(action);
            }
            Ok(_) => {}
        }
        Ok(())
    }

    fn apply_stagnation(&mut self, action: LoopAction) {
        match action {
            LoopAction::Continue => {}
            LoopAction::Steer(notice) => {
                warn!(
                    conversation_id = self.conv_id,
                    tool = %notice.tool,
                    "Tool loop stagnation warning; injecting mid-loop steering hint"
                );
                final_round::say_last(self.conversation.transcript_mut(), &notice.message);
            }
            LoopAction::Stop(LoopStopReason::RepeatedResult { tool, occurrences }) => {
                warn!(
                    conversation_id = self.conv_id,
                    tool = %tool,
                    occurrences,
                    "Model repeated a tool call that keeps bringing back the same result; moving to the answering round"
                );
                self.forced = Some(LastRound::RepeatedCalls);
            }
        }
    }

    async fn save_round(&mut self) -> Result<()> {
        self.names.save().await?;
        if let Some(journal) = self.journal {
            journal
                .round(&ResearchRound {
                    completed: self.iteration + 1,
                    transcript: self
                        .conversation
                        .input()
                        .get(self.planned_len..)
                        .map(<[CompletionInput]>::to_vec)
                        .unwrap_or_default(),
                    queries: self.calls.queries.clone(),
                    fetched: self.calls.fetched.clone(),
                    sources: self.sources.clone(),
                    retrieval_trace: self.retrieval_trace.clone(),
                    pages_read: self.calls.fetch_memory.clone(),
                    steps: self.recorder.steps(),
                    timings: self.timings.clone(),
                    elapsed_ms: self.recorder.elapsed_ms(),
                })
                .await?;
        }
        Ok(())
    }

    fn out_of_iterations(&self) -> AppError {
        warn!(
            conversation_id = self.conv_id,
            iterations = self.max_tool_rounds,
            llm_stream_ms = self.timings.llm_stream_ms,
            tool_execution_ms = self.timings.tool_execution_ms,
            tool_call_count = self.timings.tool_call_count,
            tool_success_count = self.timings.tool_success_count,
            tool_failure_count = self.timings.tool_failure_count,
            total_ms = elapsed_ms(self.started),
            "Tool calling loop exhausted iterations"
        );
        AppError::Other(
            "Tool calling loop exceeded maximum iterations without producing a final response"
                .into(),
        )
    }
}
