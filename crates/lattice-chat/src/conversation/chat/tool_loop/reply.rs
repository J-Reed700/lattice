//! What a round's reply comes to: the calls it may still make, and where its
//! text stops.

use super::emitter::StreamEmitter;
use super::final_round::{self, LastRound};
use super::RequestedCall;
use lattice_core::application::ports::llm_port::{CompletionInput, CompletionResponse};
use lattice_core::shared::error::Result;
use tracing::warn;

/// The limit that makes a round the last, if one does.
#[derive(Clone, Copy)]
pub(super) struct Ending {
    pub(super) last_round: Option<LastRound>,
    /// Set only on a last round of a turn with tools, whose calls are
    /// forbidden.
    pub(super) answer_only: Option<LastRound>,
}

pub(super) struct Reply {
    pub(super) text: String,
    pub(super) tool_calls: Vec<RequestedCall>,
    pub(super) input_tokens: Option<u64>,
    pub(super) output_tokens: Option<u64>,
}

/// Appends the model's turn to `input` and settles what the round says.
pub(super) fn settle(
    mut response: CompletionResponse,
    ending: Ending,
    input: &mut Vec<CompletionInput>,
    emitter: &StreamEmitter<'_>,
    conv_id: &str,
) -> Result<Reply> {
    tracing::info!(input_tokens = response.input_tokens, output_tokens = response.output_tokens, finish_reason = %response.finish_reason, "Native LLM completion");
    // The round that produces the answer reports the turn's usage.
    let input_tokens = Some(response.input_tokens);
    let output_tokens = Some(response.output_tokens);
    // The model's turn goes back in the provider's own shape — its
    // tool calls, and any signed or opaque reasoning, included — so
    // the results below answer calls the provider recognises.
    input.append(&mut response.replay);
    let tool_calls = requested_calls(response.tool_calls);
    let response_text = response.text;
    let dropped_calls = ending.last_round.is_some() && !tool_calls.is_empty();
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
    let mut response_text = cut_written_call(response_text, ending.answer_only, emitter, conv_id)?;
    // A last round that still emitted forbidden tool calls (whether with
    // empty text or a brief preamble like "Let me inspect the parser.")
    // must never silently persist as a finished answer: append the stop
    // note so the user knows it stopped early and can say "continue".
    if let Some(last_round) = ending.last_round.filter(|_| dropped_calls) {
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
    Ok(Reply {
        text: response_text,
        tool_calls,
        input_tokens,
        output_tokens,
    })
}

fn requested_calls(tool_calls: Vec<CompletionInput>) -> Vec<RequestedCall> {
    tool_calls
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
        .collect()
}

fn cut_written_call(
    response_text: String,
    answer_only: Option<LastRound>,
    emitter: &StreamEmitter<'_>,
    conv_id: &str,
) -> Result<String> {
    // A call written as text is cut out of the answer, and the answer
    // says why it stops there rather than ending mid-thought for no
    // visible reason.
    Ok(
        match answer_only.and_then(|last_round| {
            final_round::written_call_start(&response_text).map(|start| (start, last_round))
        }) {
            Some((start, last_round)) => {
                warn!(
                    conversation_id = conv_id,
                    "Model wrote tool calls as text in the last round; cutting them from the answer"
                );
                let kept = response_text.get(..start).unwrap_or("").trim_end();
                let note = last_round.note();
                emitter.content(note)?;
                if kept.is_empty() {
                    note.trim_start().to_string()
                } else {
                    format!("{kept}{note}")
                }
            }
            None => response_text,
        },
    )
}
