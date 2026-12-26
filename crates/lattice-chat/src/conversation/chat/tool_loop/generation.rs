//! One generation of the tool loop: streamed into the answer bubble, its
//! reasoning shown on its step, bounded by Stop and by the turn's deadline.
//!
//! The last round can need two of these (see `final_round`), which is why it
//! is a function rather than the body of the loop.

use super::clock::TurnClock;
use super::final_round::LeakedCallFilter;
use super::written_calls::{run_written_calls, WrittenCalls};
use super::{answer_was_cut_short, StreamEmitter, CUT_SHORT_NOTE, DECLINED_NOTE};
use crate::conversation::chat::cancellation::cancelled_error;
use crate::conversation::chat::turn_record::{StepGuard, TurnRecorder, TurnStepKind};
use lattice_core::application::ports::llm_port::CompletionResponse;
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::conversation::Conversation;
use lattice_core::shared::error::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tracing::info;

#[cfg(test)]
mod tests;

/// A finished generation and its step, still open so the caller can say what
/// the round came to.
pub(super) struct Generation<'r> {
    pub(super) response: CompletionResponse,
    pub(super) step: StepGuard<'r>,
}

/// Runs one generation. `written_calls` says whether a tool call the model
/// writes into its text is cut or run; it is never shown. Without a `clock`
/// this is the answering round after the deadline, bounded by Stop and its
/// output limit alone.
pub(super) async fn generate<'r>(
    llm: &dyn LLMPort,
    request: &mut Conversation,
    emitter: &StreamEmitter<'_>,
    recorder: &'r TurnRecorder,
    cancel: &CancellationToken,
    clock: Option<&TurnClock>,
    label: &str,
    written_calls: WrittenCalls<'_>,
) -> Result<Generation<'r>> {
    let started = Instant::now();
    // Begun before the call so a round that never produces a token is still a
    // visible, timed step rather than a gap. The guard ends it even on the
    // budget and cancellation returns below.
    let step = recorder.begin_guarded(TurnStepKind::Generate, label, None);
    let reasoning_progress = Mutex::new(ReasoningProgress::new());
    let filter = Mutex::new(LeakedCallFilter::new(written_calls));
    let remaining = clock.map(TurnClock::remaining).transpose()?;
    request.set_time_budget(remaining);
    request.set_no_time_limit(remaining.is_none());
    let mut response = {
        let first_text_received = AtomicBool::new(false);
        let on_text = |text: String| {
            if !text.is_empty() && !first_text_received.swap(true, Ordering::Relaxed) {
                info!(
                    label,
                    first_text_ms = started.elapsed().as_millis() as u64,
                    "LLM first answer text received"
                );
            }
            let shown = filter
                .lock()
                .map_or_else(|_| text.clone(), |mut filter| filter.push(&text));
            if shown.is_empty() {
                return Ok(());
            }
            emitter.content(&shown)
        };
        let on_reasoning = |delta: String| {
            let update = reasoning_progress
                .lock()
                .ok()
                .and_then(|mut progress| progress.push(&delta));
            if let Some(reasoning) = update.as_deref() {
                step.set_reasoning(Some(reasoning));
            }
            Ok(())
        };
        // A provider-level retry is its own step, so the answer bubble keeps its text;
        // a half marker the failed attempt left is text, and the retry starts a new round.
        let on_retry = |attempt: usize| {
            emitter.flush()?;
            *filter.lock().unwrap_or_else(PoisonError::into_inner) =
                LeakedCallFilter::new(written_calls);
            if let Ok(mut progress) = reasoning_progress.lock() {
                progress.reset();
            }
            step.set_reasoning(None);
            recorder.note(
                TurnStepKind::Retry,
                "Retrying the model",
                None,
                Some(format!("attempt {attempt}")),
            );
            Ok(())
        };
        let completion =
            llm.complete_with_reasoning_progress(&*request, &on_text, &on_reasoning, &on_retry);
        let bounded = async {
            match remaining.zip(clock) {
                Some((remaining, clock)) => timeout(remaining, completion)
                    .await
                    .map_err(|_| clock.exhausted())?,
                None => completion.await,
            }
        };
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(cancelled_error()),
            result = bounded => result,
        };
        match outcome {
            Ok(response) => response,
            Err(error) => {
                if crate::conversation::chat::cancellation::is_cancellation(&error) {
                    let (held, _) = filter
                        .lock()
                        .map(|mut filter| filter.finish())
                        .unwrap_or_default();
                    if !held.is_empty() {
                        let _ = emitter.content(&held);
                    }
                    let _ = emitter.flush();
                }
                return Err(error);
            }
        }
    };
    let (held, call) = filter
        .lock()
        .map(|mut filter| filter.finish())
        .unwrap_or_default();
    if !held.is_empty() {
        emitter.content(&held)?;
    }
    // Before the output limit is judged: a reply whose written calls run is a
    // tool round, not a cut-short answer. A call that does not read back as
    // calls is the answer it always was, and is shown after all.
    if let WrittenCalls::Run(tools) = written_calls {
        if !run_written_calls(&mut response, tools) && !call.is_empty() {
            emitter.content(&call)?;
        }
    }
    if let Some(reasoning) = response
        .reasoning
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        // Flush the last sub-threshold delta and make the persisted step
        // agree exactly with the provider's completed value.
        step.set_reasoning(Some(reasoning));
    } else if let Ok(progress) = reasoning_progress.lock() {
        step.set_reasoning(progress.text());
    }
    if answer_was_cut_short(
        &response.finish_reason,
        &response.text,
        !response.tool_calls.is_empty(),
    )? {
        emitter.content(CUT_SHORT_NOTE)?;
        response.text.push_str(CUT_SHORT_NOTE);
    }
    if response.finish_reason == "refusal" && !response.text.trim().is_empty() {
        emitter.content(DECLINED_NOTE)?;
        response.text.push_str(DECLINED_NOTE);
    }
    emitter.flush()?;
    Ok(Generation { response, step })
}

/// What to show while the model is producing no text. Later rounds follow tool
/// results, so they say so.
pub(super) fn thinking_label(iteration: usize) -> &'static str {
    if iteration == 0 {
        "Thinking"
    } else {
        "Reading what it found and thinking"
    }
}

/// Batch token-sized reasoning deltas before emitting a replacement step so
/// React does not rerender once per token, then let the completed provider
/// value replace this capture before the step is persisted.
///
/// Wire-compatible `O(R)` coalescing: because `TurnStepDto` replaces the step
/// payload in place over IPC, emitting every constant-size delta copies `O(R^2)`
/// bytes across a long reasoning trace. Scaling both the char stride and timer
/// interval proportionally to the already-emitted length keeps total IPC bytes
/// `O(R)` while preserving immediate feedback on short traces and exact final
/// reasoning when generation completes.
struct ReasoningProgress {
    text: String,
    chars: usize,
    last_sent_chars: usize,
    last_sent_at: Instant,
}

impl ReasoningProgress {
    const MIN_EMIT_CHARS: usize = 160;
    const MAX_EMIT_DELAY: Duration = Duration::from_millis(120);
    /// Emit again once accumulated reasoning grows by at least 1/8th (12.5%) of
    /// what was already sent, bounding cumulative IPC volume to `<= ~9 * R`.
    const GROWTH_DIVISOR: usize = 8;

    fn new() -> Self {
        Self {
            text: String::new(),
            chars: 0,
            last_sent_chars: 0,
            last_sent_at: Instant::now(),
        }
    }

    fn push(&mut self, delta: &str) -> Option<String> {
        if !delta.is_empty() {
            self.chars = self.chars.saturating_add(delta.chars().count());
            self.text.push_str(delta);
        }
        if self.chars == self.last_sent_chars || self.text.trim().is_empty() {
            return None;
        }
        let min_chars = Self::MIN_EMIT_CHARS.max(self.last_sent_chars / Self::GROWTH_DIVISOR);
        let scaled_delay_ms = (self.last_sent_chars / Self::GROWTH_DIVISOR) as u64;
        let max_delay = Self::MAX_EMIT_DELAY.max(Duration::from_millis(scaled_delay_ms));
        let should_emit = self.last_sent_chars == 0
            || self.chars.saturating_sub(self.last_sent_chars) >= min_chars
            || self.last_sent_at.elapsed() >= max_delay;
        if !should_emit {
            return None;
        }
        self.last_sent_chars = self.chars;
        self.last_sent_at = Instant::now();
        Some(self.text.clone())
    }

    fn reset(&mut self) {
        self.text.clear();
        self.chars = 0;
        self.last_sent_chars = 0;
        self.last_sent_at = Instant::now();
    }

    fn text(&self) -> Option<&str> {
        (!self.text.trim().is_empty()).then_some(self.text.as_str())
    }
}
