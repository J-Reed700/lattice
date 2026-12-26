//! One path from gathered evidence to a model's answer: [`BudgetAllocation`]
//! divides the model's window, this service selects the evidence that fits,
//! renders one typed request and calls the model at the caller's priority.
//! Nothing is clipped: a request whose fixed parts or required evidence do not
//! fit is refused with [`PromptBudgetExceeded`], and evidence left out is
//! reported by id. [`measure`] counts a request exactly as it would be sent.

use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::application::ports::llm_port::{
    CompletionInput, ContentPart, ImagePart, InferencePriority, SamplingOverride, ThinkingMode,
    TEMPLATE_TOKENS_FOR_ANSWER, TEMPLATE_TOKENS_PER_MESSAGE,
};
use crate::application::ports::LLMPort;
use crate::application::services::completion_input::attach_images_to_last_user;
use crate::application::services::context_assembler::{
    BudgetAllocation, BudgetError, BudgetRequest, ContextAccounting, EvidenceBudget, HistoryCharge,
    ModelCapacity, PromptBudgetExceeded, TokenAccounting, MESSAGE_FRAMING_TOKENS,
};
use crate::shared::error::AppError;

/// One piece of evidence, under the id its caller resolves it by.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidencePassage {
    /// Stable id: a chunk id, a message id. Reported back in
    /// [`GroundedOutput::used_evidence_ids`] when the passage was carried.
    pub id: String,
    /// Written before the text, e.g. `[3]` or `USER:`. May be empty.
    pub label: String,
    pub text: String,
    /// Higher is kept longer under [`EvidenceSelection::BestFirst`]. Ties keep
    /// input order.
    pub rank: f32,
}

impl EvidencePassage {
    fn render(&self) -> String {
        if self.label.is_empty() {
            self.text.clone()
        } else {
            format!("{} {}", self.label, self.text)
        }
    }
}

/// `text` as passages of at most `max_chars`, in order, for a caller whose
/// evidence is one long text: paragraphs where it has them, and long
/// paragraphs cut at whitespace. With [`EvidenceSelection::Prefix`] the model
/// then reads as much of the opening as the window holds, ending on a whole
/// passage. Ids are `{id_prefix}:{n}`; earlier passages rank higher.
pub fn passages_from_text(id_prefix: &str, text: &str, max_chars: usize) -> Vec<EvidencePassage> {
    let max_chars = max_chars.max(1);
    let mut pieces: Vec<String> = Vec::new();
    for paragraph in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let mut rest = paragraph;
        while rest.chars().count() > max_chars {
            let end = rest
                .char_indices()
                .nth(max_chars)
                .map_or(rest.len(), |(index, _)| index);
            let cut = rest
                .get(..end)
                .and_then(|head| head.rfind(char::is_whitespace))
                .filter(|space| *space > 0)
                .unwrap_or(end);
            let (head, tail) = rest.split_at(cut);
            pieces.push(head.trim().to_string());
            rest = tail.trim_start();
        }
        if !rest.is_empty() {
            pieces.push(rest.to_string());
        }
    }
    let count = pieces.len().max(1) as f32;
    pieces
        .into_iter()
        .enumerate()
        .map(|(index, text)| EvidencePassage {
            id: format!("{id_prefix}:{index}"),
            label: String::new(),
            text,
            rank: 1.0 - index as f32 / count,
        })
        .collect()
}

/// What happens to evidence the window cannot hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EvidenceSelection {
    /// Every passage is carried, or the request is refused.
    #[default]
    All,
    /// Highest rank first: a passage that does not fit is left out and the
    /// next is tried.
    BestFirst,
    /// In the order given, stopping at the first that does not fit, so what is
    /// carried is a contiguous opening of the material.
    Prefix,
}

/// A message of earlier conversation or memory sent ahead of the task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub role: String,
    pub content: String,
}

/// How the call queues at the backend and how it samples.
#[derive(Debug, Clone, Default)]
pub struct CallOptions {
    pub priority: InferencePriority,
    pub cancel: Option<CancellationToken>,
    pub cache_key: Option<String>,
    pub sampling: Option<SamplingOverride>,
    /// Fallback sampling applied when the resolved backend runs with thinking
    /// off (e.g., `ThinkingOverride::Off`, `AlwaysOff`, or a non-reasoning model),
    /// while leaving thinking models on their own sampling profile.
    pub non_thinking_sampling: Option<SamplingOverride>,
    pub time_budget: Option<Duration>,
    /// No elapsed-time limit, for cancellable work a slow model must not
    /// fail. Stall detection and retry limits still apply.
    pub no_time_limit: bool,
    pub reasoning_effort: Option<String>,
    pub thinking: ThinkingMode,
    /// Ask for first-token log-probabilities when supported by the backend.
    pub want_logprobs: bool,
}

/// Where answer text goes while the model writes it.
pub struct Streaming<'a> {
    pub on_text: &'a (dyn Fn(String) -> crate::shared::error::Result<()> + Send + Sync),
    /// Set to have a broken connection retried. Hears each new attempt, after
    /// which the text delivered so far is void.
    pub on_retry: Option<&'a (dyn Fn(usize) -> crate::shared::error::Result<()> + Send + Sync)>,
}

pub use crate::application::services::model_contract::request::GroundedRequest;

/// The answer, and what it was built from.
#[derive(Debug, Clone)]
pub struct GroundedOutput {
    pub text: String,
    /// Ids of the passages the request carried, in the order given.
    pub used_evidence_ids: Vec<String>,
    pub accounting: ContextAccounting,
    /// Why the model stopped, as the provider reported it.
    pub finish_reason: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// First-token log-probabilities when requested via `CallOptions::want_logprobs`.
    pub first_token_logprobs: Option<Vec<(String, f32)>>,
}

impl GroundedOutput {
    /// How the reply ended.
    pub fn finish(&self) -> crate::application::ports::llm_port::Finish {
        crate::application::ports::llm_port::Finish::of(&self.finish_reason)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GroundedGenerationError {
    /// The window cannot hold the request: the model is too small, or the
    /// fixed parts or required evidence overflow.
    #[error(transparent)]
    Budget(#[from] BudgetError),
    /// The model call failed.
    #[error(transparent)]
    Model(AppError),
}

impl GroundedGenerationError {
    /// The overflow, when that is why the request was refused.
    pub fn overflow(&self) -> Option<&PromptBudgetExceeded> {
        match self {
            Self::Budget(BudgetError::Overflow(overflow)) => Some(overflow),
            _ => None,
        }
    }
}

impl From<GroundedGenerationError> for AppError {
    fn from(error: GroundedGenerationError) -> Self {
        match error {
            GroundedGenerationError::Budget(error) => error.into(),
            GroundedGenerationError::Model(error) => error,
        }
    }
}

/// The evidence room a request would get before any evidence is added: for a
/// caller that must split its material into parts the window can hold.
pub fn evidence_room(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> Result<usize, GroundedGenerationError> {
    Ok(plan(llm, request)?.budget.total())
}

/// The output room the planner gives a request, after its cap at half the window.
pub fn output_room(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> Result<usize, GroundedGenerationError> {
    Ok(plan(llm, request)?.allocation.output_reserved)
}

/// Passage tokens the chunker aims for (the embedding input policy's
/// retrieval target). Used only when the library's passages cannot be
/// measured, to size how deep a search reads.
pub const ASSUMED_PASSAGE_TOKENS: usize = 480;

/// How many passages a search reads: as many as `evidence_tokens` can carry
/// at what one of this library's passages measures, so a large window is
/// handed enough to fill it and a small one is not handed a pile it must
/// throw away. Rounded up: the prompt's best-first fill, not this count,
/// decides what goes in.
pub fn retrieval_depth(
    evidence_tokens: usize,
    passage_chars: Option<usize>,
    chars_per_token: f64,
) -> usize {
    let passage_tokens = passage_chars
        .map(|chars| crate::application::ports::llm_port::tokens_for_chars(chars, chars_per_token))
        .unwrap_or(ASSUMED_PASSAGE_TOKENS)
        .max(1);
    evidence_tokens.div_ceil(passage_tokens).max(1)
}

/// The blank line written between two passages.
const PASSAGE_SEPARATOR_TOKENS: usize = 1;

/// The cost a passage is charged when carried, its separator included.
pub fn passage_tokens(
    llm: &dyn crate::application::ports::TokenCounting,
    passage: &EvidencePassage,
) -> usize {
    llm.count_tokens(&passage.render()) + PASSAGE_SEPARATOR_TOKENS
}

struct Planned {
    allocation: BudgetAllocation,
    budget: EvidenceBudget,
    instruction_tokens: usize,
    task_tokens: usize,
    history_tokens: usize,
}

fn message_tokens(
    llm: &dyn crate::application::ports::TokenCounting,
    role: &str,
    content: &str,
) -> usize {
    llm.count_tokens(role) + llm.count_tokens(content) + MESSAGE_FRAMING_TOKENS
}

/// What the model charges for `images`, by the geometry each was fitted to.
fn image_tokens(images: &[ImagePart]) -> usize {
    images.iter().map(|image| image.tokens as usize).sum()
}

fn plan(llm: &dyn LLMPort, request: &GroundedRequest) -> Result<Planned, GroundedGenerationError> {
    let instruction_tokens = if request.instructions().trim().is_empty() {
        0
    } else {
        message_tokens(llm, "system", request.instructions())
    };
    let task_tokens = message_tokens(
        llm,
        "user",
        &[
            request.task(),
            request.evidence_heading(),
            request.closing(),
        ]
        .join("\n\n"),
    ) + image_tokens(request.images());
    let history_tokens: usize = request
        .history()
        .iter()
        .map(|item| message_tokens(llm, &item.role, &item.content))
        .sum();
    let mut capacity = ModelCapacity::new(llm.model_name(), llm.max_context_tokens())
        .with_accounting(TokenAccounting::Estimated)
        .with_output_scale(request.output_scale());
    if request.output_tokens() > 0 {
        capacity = capacity.with_output_limit(request.output_tokens());
    }
    let allocation = BudgetAllocation::plan(
        &capacity,
        &BudgetRequest::new(instruction_tokens, 0, task_tokens)
            .with_history(HistoryCharge::Carried(history_tokens)),
    )?;
    // History is sent whole, so a history the window cannot hold is the same
    // refusal as an instruction that does not fit.
    if history_tokens > allocation.available {
        return Err(BudgetError::Overflow(PromptBudgetExceeded {
            required: allocation.fixed + history_tokens,
            available: allocation.input_budget,
        })
        .into());
    }
    let room = request
        .evidence_limit()
        .map_or(allocation.evidence, |limit| limit.min(allocation.evidence));
    Ok(Planned {
        budget: EvidenceBudget::new(room),
        allocation,
        instruction_tokens,
        task_tokens,
        history_tokens,
    })
}

/// Indices of the passages carried, in input order.
fn select(
    passages: &[EvidencePassage],
    costs: &[usize],
    selection: EvidenceSelection,
    budget: &mut EvidenceBudget,
) -> Vec<usize> {
    let mut kept = Vec::new();
    match selection {
        EvidenceSelection::All => {
            let total: usize = costs.iter().sum();
            if total <= budget.remaining() {
                budget.charge(total);
                kept.extend(0..passages.len());
            }
        }
        EvidenceSelection::Prefix => {
            for (index, cost) in costs.iter().enumerate() {
                if *cost > budget.remaining() {
                    break;
                }
                budget.charge(*cost);
                kept.push(index);
            }
        }
        EvidenceSelection::BestFirst => {
            let mut order: Vec<usize> = (0..passages.len()).collect();
            // Stable, so equal ranks keep the caller's order.
            order.sort_by(|a, b| {
                let rank = |index: &usize| passages.get(*index).map_or(0.0, |p| p.rank);
                rank(b)
                    .partial_cmp(&rank(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let ranked_costs: Vec<(usize, usize)> = order
                .into_iter()
                .filter_map(|index| costs.get(index).map(|cost| (index, *cost)))
                .collect();
            kept = budget
                .select(&ranked_costs, |(_, cost)| *cost)
                .into_iter()
                .map(|(index, _)| *index)
                .collect();
            kept.sort_unstable();
        }
    }
    kept
}

fn render_user_message(request: &GroundedRequest, carried: &[&EvidencePassage]) -> String {
    let body = carried
        .iter()
        .map(|passage| passage.render())
        .collect::<Vec<_>>()
        .join("\n\n");
    let evidence = match (body.is_empty(), request.evidence_heading().is_empty()) {
        (true, _) => String::new(),
        (false, true) => body,
        (false, false) => format!("{}\n{body}", request.evidence_heading()),
    };
    [request.task(), evidence.as_str(), request.closing()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Plan, select and call one grounded request.
///
/// # Errors
///
/// - [`GroundedGenerationError::Budget`] when the model cannot hold the
///   request: instructions, task and history too large, evidence the caller
///   required whole that does not fit, or evidence of which nothing fits.
/// - [`GroundedGenerationError::Model`] when the call fails or answers with a
///   tool call nobody offered.
pub async fn generate(
    llm: &dyn LLMPort,
    request: GroundedRequest,
) -> Result<GroundedOutput, GroundedGenerationError> {
    run(llm, request, None).await
}

/// [`generate`], delivering the answer's text as it arrives.
///
/// # Errors
///
/// As [`generate`]; an error a callback returns fails the call.
pub async fn generate_streaming(
    llm: &dyn LLMPort,
    request: GroundedRequest,
    streaming: &Streaming<'_>,
) -> Result<GroundedOutput, GroundedGenerationError> {
    run(llm, request, Some(streaming)).await
}

/// What a request measures against the window: exact where the backend can
/// count, the planner's estimate otherwise. Never an accounting error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measured {
    /// The prompt as sent — the system message, the history and the rendered
    /// user message — with the chat template's framing.
    pub prompt_tokens: usize,
    /// Whether `prompt_tokens` is the backend's own count: it can count, and
    /// the count succeeded.
    pub exact: bool,
    /// The planner's count of the same request: instructions, task, history
    /// and the evidence carried.
    pub estimated: usize,
    /// The input the planner allows: the window less the answer's
    /// reservation and the safety margin.
    pub allowed: usize,
}

impl Measured {
    /// Whether the prompt fits what the planner allows. One that does still
    /// leaves the answer's reservation and the margin below the window, so no
    /// gate that refuses a prompt filling the window refuses it.
    pub fn fits(&self) -> bool {
        self.prompt_tokens <= self.allowed
    }

    /// Tokens over what the planner allows; zero when the prompt fits.
    pub fn over(&self) -> usize {
        self.prompt_tokens.saturating_sub(self.allowed)
    }
}

/// The room to try after a request built with `room` tokens of material
/// measured over: the material it carried, scaled by the room its skeleton
/// leaves over what the prompt beside that skeleton measured. Every token of
/// the overflow is blamed on the material, which shrinks too far rather than
/// too little. Always below `room`; halved when the measurement says nothing
/// better.
pub fn shrunk(room: usize, skeleton_tokens: usize, measured: &Measured) -> usize {
    let material = measured.estimated.saturating_sub(skeleton_tokens);
    let beside = measured.allowed.saturating_sub(skeleton_tokens);
    let next = material
        .saturating_mul(beside)
        .checked_div(measured.prompt_tokens.saturating_sub(skeleton_tokens))
        .unwrap_or(0);
    if next < room && measured.prompt_tokens > measured.allowed {
        next
    } else {
        room / 2
    }
}

/// [`measure`] by the planner's estimate alone, with no call to the backend:
/// for a caller sizing material before it counts.
///
/// # Errors
///
/// As [`measure`].
pub fn estimate(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> Result<Measured, GroundedGenerationError> {
    Ok(prepare(llm, request)?.estimated())
}

/// `request` measured as [`generate`] would send it: the same evidence
/// selected and the same messages assembled, counted once with the backend's
/// tokenizer, plus the chat template's framing. A backend that cannot count,
/// or whose count fails, is measured by the planner's estimate.
///
/// For a decision that is final: it may cost a round trip to the server.
///
/// # Errors
///
/// [`GroundedGenerationError::Budget`] when the planner refuses the request
/// as [`generate`] would. A count that fails is never an error.
pub async fn measure(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> Result<Measured, GroundedGenerationError> {
    let prepared = prepare(llm, request)?;
    let estimated = prepared.estimated();
    if !llm.counts_tokens_exactly() {
        return Ok(estimated);
    }
    let input = assemble(request, &carried(request.evidence(), &prepared.kept));
    let framing = TEMPLATE_TOKENS_PER_MESSAGE * input.len() + TEMPLATE_TOKENS_FOR_ANSWER;
    match llm.count_tokens_exact(&prompt_text(&input)).await {
        Ok(tokens) => Ok(Measured {
            prompt_tokens: tokens + framing + image_tokens(request.images()),
            exact: true,
            ..estimated
        }),
        Err(error) => {
            tracing::debug!(%error, "The backend could not count the prompt; measuring by the estimate");
            Ok(estimated)
        }
    }
}

/// Whether the window holds `request` as it stands: [`measure`] counts it
/// exactly where the backend can, by the planner's estimate where it cannot.
/// A request the planner refuses does not fit.
pub async fn fits(llm: &dyn LLMPort, request: &GroundedRequest) -> bool {
    measure(llm, request)
        .await
        .is_ok_and(|measured| measured.fits())
}

/// A request planned and its evidence chosen: what [`run`] sends and
/// [`measure`] counts.
struct Prepared {
    allocation: BudgetAllocation,
    accounting: ContextAccounting,
    /// Indices of the passages carried, in input order.
    kept: Vec<usize>,
}

impl Prepared {
    fn estimated(&self) -> Measured {
        Measured {
            prompt_tokens: self.accounting.total_input,
            exact: false,
            estimated: self.accounting.total_input,
            allowed: self.allocation.input_budget,
        }
    }
}

fn prepare(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
) -> Result<Prepared, GroundedGenerationError> {
    let Planned {
        allocation,
        mut budget,
        instruction_tokens,
        task_tokens,
        history_tokens,
    } = plan(llm, request)?;

    let costs: Vec<usize> = request
        .evidence()
        .iter()
        .map(|passage| passage_tokens(llm, passage))
        .collect();
    let kept = select(request.evidence(), &costs, request.selection(), &mut budget);
    // Evidence was the point of the call. Carrying none of it — or less than
    // the caller required — would answer ungrounded under a grounded name.
    if !request.evidence().is_empty() && kept.is_empty() {
        let needed = match request.selection() {
            EvidenceSelection::All => costs.iter().sum(),
            EvidenceSelection::Prefix => costs.first().copied().unwrap_or(0),
            EvidenceSelection::BestFirst => costs.iter().copied().min().unwrap_or(0),
        };
        return Err(BudgetError::Overflow(PromptBudgetExceeded {
            required: allocation.fixed + history_tokens + needed,
            available: allocation.fixed + history_tokens + budget.total(),
        })
        .into());
    }

    let mut accounting = ContextAccounting::from_allocation(&allocation, llm.model_name());
    accounting.fixed_policy = instruction_tokens;
    accounting.current_input = task_tokens;
    accounting.recent_history = history_tokens;
    accounting.document_evidence = budget.total() - budget.remaining();
    accounting.total_input =
        instruction_tokens + task_tokens + history_tokens + accounting.document_evidence;
    accounting.evicted = request
        .evidence()
        .iter()
        .enumerate()
        .filter(|(index, _)| !kept.contains(index))
        .map(|(_, passage)| format!("evidence:{}", passage.id))
        .collect();
    Ok(Prepared {
        allocation,
        accounting,
        kept,
    })
}

/// The passages at `kept`, in input order.
fn carried<'a>(evidence: &'a [EvidencePassage], kept: &[usize]) -> Vec<&'a EvidencePassage> {
    kept.iter()
        .filter_map(|index| evidence.get(*index))
        .collect()
}

/// The messages `request` sends with `carried`: its instructions, its
/// history, then the user message. One assembly for what is sent and what is
/// measured, so the two cannot drift apart.
fn assemble(request: &GroundedRequest, carried: &[&EvidencePassage]) -> Vec<CompletionInput> {
    let mut input = Vec::new();
    if !request.instructions().trim().is_empty() {
        input.push(CompletionInput::Message {
            role: "system".into(),
            content: request.instructions().to_string(),
        });
    }
    input.extend(
        request
            .history()
            .iter()
            .map(|item| CompletionInput::Message {
                role: item.role.clone(),
                content: item.content.clone(),
            }),
    );
    input.push(CompletionInput::Message {
        role: "user".into(),
        content: render_user_message(request, carried),
    });
    attach_images_to_last_user(&mut input, request.images().to_vec());
    input
}

/// The text a tokenizer reads in `input`: each message's role and content,
/// joined by newlines, as the scheduler renders a request to count it.
/// An image is no text: it is charged by [`image_tokens`]. [`assemble`]
/// writes nothing but messages.
fn prompt_text(input: &[CompletionInput]) -> String {
    let mut read = Vec::new();
    for item in input {
        match item {
            CompletionInput::Message { role, content } => {
                read.extend([role.as_str(), content.as_str()]);
            }
            CompletionInput::Multimodal { role, parts } => {
                read.push(role.as_str());
                read.extend(parts.iter().filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::Image(_) => None,
                }));
            }
            _ => {}
        }
    }
    read.join("\n")
}

async fn run(
    llm: &dyn LLMPort,
    request: GroundedRequest,
    streaming: Option<&Streaming<'_>>,
) -> Result<GroundedOutput, GroundedGenerationError> {
    let Prepared {
        allocation,
        accounting,
        kept,
    } = prepare(llm, &request)?;
    let carried = carried(request.evidence(), &kept);
    let input = assemble(&request, &carried);

    // Room the input leaves unused goes to the answer only when asked: the
    // margin stays reserved either way, and any headroom kept for a follow-up
    // step (such as the structured answer carrying a prose draft) stays free.
    let output_tokens = if request.output_fills_window() {
        (allocation.output_reserved
            + allocation
                .input_budget
                .saturating_sub(accounting.total_input))
        .saturating_sub(request.output_headroom())
        .max(allocation.output_reserved)
    } else {
        allocation.output_reserved
    };
    let completion = request.completion(input, u32::try_from(output_tokens).ok());
    let response = match streaming {
        None => llm.complete(&completion).await,
        Some(Streaming {
            on_text,
            on_retry: None,
        }) => llm.complete_with_progress(&completion, on_text).await,
        Some(Streaming {
            on_text,
            on_retry: Some(on_retry),
        }) => {
            llm.complete_with_retry_progress(&completion, on_text, on_retry)
                .await
        }
    }
    .map_err(GroundedGenerationError::Model)?;
    if !response.tool_calls.is_empty() {
        return Err(GroundedGenerationError::Model(AppError::InvalidState(
            "Unexpected tool call in grounded generation".into(),
        )));
    }

    Ok(GroundedOutput {
        text: response.text,
        used_evidence_ids: carried.iter().map(|passage| passage.id.clone()).collect(),
        accounting,
        finish_reason: response.finish_reason,
        input_tokens: response.input_tokens,
        output_tokens: response.output_tokens,
        first_token_logprobs: response.first_token_logprobs,
    })
}

#[cfg(test)]
mod tests;
