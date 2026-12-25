//! Learning's structured model calls: one schema-constrained request, or, for
//! authoring work, a prose draft followed by a schema-constrained answer built
//! from it, since asking for a format while thinking costs small models their
//! structured-output accuracy. The answer step continues the draft's
//! conversation, so it reuses the prompt the server just read.

use lattice_core::shared::hash::sha256_hex;
use serde_json::{json, Value};

use crate::model_call::ErrorClass;
use crate::outline_progress::OutlineProgress;
use crate::{lesson_drafts, lesson_progress, model_call};
#[cfg(test)]
use lattice_core::application::ports::llm_port::CompletionResponse;
use lattice_core::application::ports::llm_port::{Finish, ThinkingMode};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::grounded_generation::{
    self, GroundedOutput, GroundedRequest, Streaming,
};
use lattice_core::application::services::model_contract::ask;
#[cfg(test)]
use lattice_core::application::services::model_contract::{
    answer, tagged, ContractCall, CutOffRemedy, Transport, CORRECTION_LEAD,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::protocol::Protocol;

pub(crate) use lattice_core::application::services::model_contract::refusal;

/// Room kept beside the draft for the answer step's own request and the
/// framing of the two extra messages.
const ANSWER_STEP_OVERHEAD_TOKENS: usize = 256;

/// Names a saved draft's checkpoint; a change to the drafting protocol must
/// not resume a draft written under the old one.
const DRAFT_CHECKPOINT_POLICY: Protocol = lattice_core::protocol!("reason-first-draft", 1);

/// Opens the paragraph a two-step call adds to its system message. The
/// paragraph stays in the answer step too, so both requests share their
/// opening and the answer step reads as the promised second step.
const TWO_STEPS: &str = "Answer in two steps. Step 1, now: work through the task in prose.";

/// Closes that paragraph, after the call's own brief.
const DRAFT_CLOSE: &str = "Write out everything the final answer needs, in full. Step 2 is requested separately and turns this draft into the final answer.";

/// Opens the answer step's request. It names no format: the schema travels
/// with the request and the server holds the answer to it.
const ANSWER_STEP_LEAD: &str = "Step 2: give the final answer from your draft. Keep its content, wording, numbers, citations and answers.";

/// The sentence only the `answer()` path adds to the answer step.
const COPY_EXACTLY: &str = "Copy quotations and identifiers exactly as the task supplies them.";

/// Closes the answer step's request.
const ANSWER_STEP_CLOSE: &str =
    "Where the draft left something out or stopped early, complete it from the task.";

/// The answer step's request as the `answer()` path sends it.
fn answer_step_task() -> String {
    format!("{ANSWER_STEP_LEAD} {COPY_EXACTLY} {ANSWER_STEP_CLOSE}")
}

/// Closes a task sent again without the answer it refused, for a window too
/// full to carry that answer. Like [`ANSWER_STEP_LEAD`] it names no format.
#[cfg(test)]
const RESTATE: &str = "An earlier answer to this task could not be used, so avoid this:";

/// What a learning call's window refusal says does not fit.
pub(crate) const MATERIAL_DOES_NOT_FIT: &str = "The requested learning material does not fit";

/// Which knob in [`model_call`] decides whether a call reasons first.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CallKind {
    /// Outlines, lessons and the reviews that judge them.
    Authoring,
    /// Checks that choose among fixed verdicts.
    Classifier,
}

impl CallKind {
    fn reasons_first(self) -> bool {
        match self {
            Self::Authoring => model_call::REASON_FIRST_AUTHORING,
            Self::Classifier => model_call::REASON_FIRST_CLASSIFIERS,
        }
    }
}

/// How a two-step call describes its work.
#[derive(Clone, Copy)]
pub(crate) struct ReasonFirst<'a> {
    pub kind: CallKind,
    /// What the call produces, for progress text and logs: "the lesson".
    pub subject: &'a str,
    /// What the prose step works through, in whole sentences. It names no
    /// output format.
    pub brief: &'a str,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    /// The only request of a one-step call.
    Direct,
    /// The prose step of a two-step call.
    Draft,
    /// The schema-constrained step that answers from the draft.
    Answer,
    /// A request the driver derived from a reply: more room, or a correction.
    Followup,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Draft => "draft",
            Self::Answer => "answer",
            Self::Followup => "follow-up",
        }
    }
}

#[cfg(test)]
pub(crate) async fn complete_json(
    llm: &dyn LLMPort,
    call: &ContractCall,
    system: &str,
    prompt: String,
    schema: Value,
    output_tokens: usize,
) -> Result<String> {
    complete_json_with_progress(llm, call, system, prompt, schema, output_tokens, None).await
}

#[cfg(test)]
pub(crate) async fn complete_json_with_progress(
    llm: &dyn LLMPort,
    call: &ContractCall,
    system: &str,
    prompt: String,
    schema: Value,
    output_tokens: usize,
    progress: Option<&OutlineProgress>,
) -> Result<String> {
    complete_checked(
        llm,
        call,
        system,
        prompt,
        schema,
        output_tokens,
        progress,
        None,
        |text| Ok(text.to_owned()),
    )
    .await
}

/// Work through the task in prose, then answer it under `schema` from that
/// draft. A call whose knob is off, or whose window cannot hold the prompt, a
/// draft as long as the answer and the answer itself, is made in one step.
///
/// Inside a lesson job the draft is checkpointed, so a job interrupted
/// between the steps resumes at the answer.
#[cfg(test)]
pub(crate) async fn complete_reasoned_json(
    llm: &dyn LLMPort,
    call: &ContractCall,
    system: &str,
    prompt: String,
    schema: Value,
    output_tokens: usize,
    progress: Option<&OutlineProgress>,
    reasoning: ReasonFirst<'_>,
) -> Result<String> {
    complete_checked(
        llm,
        call,
        system,
        prompt,
        schema,
        output_tokens,
        progress,
        Some(reasoning),
        |text| Ok(text.to_owned()),
    )
    .await
}

/// Make a learning call, in one step or, with `reasoning`, in two as
/// [`complete_reasoned_json`] describes, and turn its answer into data with
/// `accept`. An answer `accept` refuses (see [`refusal`]) is asked for once
/// more in the same conversation, saying what was wrong; only the answer step
/// is asked again, so a two-step call keeps its draft. A second refusal fails
/// the call with [`AppError::ModelAnswerUnusable`] and the second reason.
#[cfg(test)]
pub(crate) async fn complete_checked<T>(
    llm: &dyn LLMPort,
    call: &ContractCall,
    system: &str,
    prompt: String,
    schema: Value,
    output_tokens: usize,
    progress: Option<&OutlineProgress>,
    reasoning: Option<ReasonFirst<'_>>,
    accept: impl Fn(&str) -> Result<T> + Send + Sync,
) -> Result<T> {
    complete_checked_request(
        llm,
        call,
        model_call::structured(system, prompt, schema, output_tokens),
        progress,
        reasoning,
        accept,
    )
    .await
}

/// [`complete_checked`] for a request built whole, as a site that packs its
/// own material builds it at the room [`model_call::send_fitted`] settled.
/// The answer's reservation is the request's `output_tokens`.
///
/// The two-step form continues the request's user message, which a learning
/// request carries in its task. One that also carries evidence passages,
/// which the planner selects, is made in one step.
async fn discard_draft_on(key: &str, error: &AppError) -> Result<()> {
    // An unusable or oversized answer may stem from a flawed draft, so retry from a fresh draft.
    if matches!(
        ErrorClass::of(error),
        ErrorClass::Unusable | ErrorClass::DoesNotFit
    ) {
        lesson_drafts::record_checkpoint(key, Value::Null).await?;
    }
    Ok(())
}

#[cfg(test)]
async fn one_step_call<T>(
    llm: &dyn LLMPort,
    call: &ContractCall,
    mut request: GroundedRequest,
    progress: Option<&OutlineProgress>,
    native: bool,
    accept: impl Fn(&str) -> Result<T> + Send + Sync,
) -> Result<T> {
    if native {
        enable_native_thinking(&mut request);
    }
    let direct = Learning {
        call,
        progress,
        step: Step::Direct,
    };
    answer(llm, call, &direct, request, &accept).await
}

#[cfg(test)]
pub(crate) async fn complete_checked_request<T>(
    llm: &dyn LLMPort,
    call: &ContractCall,
    request: GroundedRequest,
    progress: Option<&OutlineProgress>,
    reasoning: Option<ReasonFirst<'_>>,
    accept: impl Fn(&str) -> Result<T> + Send + Sync,
) -> Result<T> {
    let drafted = match reasoning_for(llm, &request, reasoning) {
        Reasoning::Draft(plan) => {
            match run_draft(llm, &request, *plan, progress, DraftBy::Call(call)).await? {
                Some(drafted) => drafted,
                None => return one_step_call(llm, call, request, progress, false, accept).await,
            }
        }
        Reasoning::Native => {
            return one_step_call(llm, call, request, progress, true, accept).await
        }
        Reasoning::Direct => {
            return one_step_call(llm, call, request, progress, false, accept).await;
        }
    };
    lesson_progress::stage(structuring(drafted.subject, drafted.tokens));
    let answering = Learning {
        call,
        progress,
        step: Step::Answer,
    };
    let value = match answer(llm, call, &answering, drafted.answer_step, &accept).await {
        Ok(value) => value,
        Err(error) => {
            discard_draft_on(&drafted.key, &error).await?;
            return Err(error);
        }
    };
    two_step_completed(drafted.subject, drafted.reused, drafted.tokens);
    Ok(value)
}

/// Who sends a draft: the old driver under a contract's call, or the layer's transport as plain steps.
enum DraftBy<'a> {
    #[cfg(test)]
    Call(&'a ContractCall),
    Steps,
    #[cfg(not(test))]
    #[allow(dead_code)]
    _Marker(std::marker::PhantomData<&'a ()>),
}

/// How `complete_checked_request` or `Asking::send` runs a request.
enum Reasoning<'a> {
    Draft(Box<DraftPlan<'a>>),
    Native,
    Direct,
}

/// What a request drafts with, when it is answered in two steps.
struct DraftPlan<'a> {
    subject: &'a str,
    paragraph: String,
    /// The draft step.
    request: GroundedRequest,
    /// The user message the draft reads, as the request renders it.
    prompt: String,
    key: String,
}

/// Enables native on-demand thinking on `request`, defaulting
/// `reasoning_effort` to `"medium"` when unset so models whose template
/// defaults omitted effort to `"xhigh"` (such as Qwen 3.8) use balanced
/// reasoning instead of overthinking into tens of thousands of tokens.
fn enable_native_thinking(request: &mut GroundedRequest) {
    request.call.thinking = ThinkingMode::On;
    if request.call.reasoning_effort.is_none() {
        request.call.reasoning_effort = Some("medium".into());
    }
}

/// Decides once whether `request` runs a two-step prose draft, native thinking,
/// or a direct one-step call.
fn reasoning_for<'a>(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
    reasoning: Option<ReasonFirst<'a>>,
) -> Reasoning<'a> {
    // A model that thinks before every answer or supports on-demand native
    // thinking reasons first already, and Claude's reasoning-extraction
    // classifier refuses the prose draft as a request for its chain of
    // thought: every draft came back empty, each billed for its whole prompt.
    let Some(reasoning) = reasoning
        .filter(|reasoning| reasoning.kind.reasons_first())
        .filter(|_| request.evidence().is_empty())
        .filter(|_| !llm.thinks_before_answering())
    else {
        return Reasoning::Direct;
    };
    if llm.supports_native_thinking() {
        return Reasoning::Native;
    }
    match build_draft_plan(llm, request, reasoning) {
        Some(plan) => Reasoning::Draft(Box::new(plan)),
        None => Reasoning::Direct,
    }
}

/// Builds the draft plan once `reasoning_for` decided a two-step prose draft
/// applies; returns `None` when the window cannot hold a draft beside Step 2.
fn build_draft_plan<'a>(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
    reasoning: ReasonFirst<'a>,
) -> Option<DraftPlan<'a>> {
    let subject = reasoning.subject;
    let paragraph = format!("{TWO_STEPS} {} {DRAFT_CLOSE}", reasoning.brief);
    let draft_request = request.draft_step(&paragraph);
    let prompt = [request.task(), request.closing()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    // A draft cut to fit a small window helps less than it costs, so such a
    // window gets the one-step call instead. Otherwise, leave only the actual
    // room Step 2 needs (its answer reservation plus framing overhead) so the
    // draft is bounded solely by what Step 2 can physically carry.
    let room = model_call::source_room(llm, &draft_request, usize::MAX);
    let output_tokens = grounded_generation::output_room(llm, &draft_request)
        .unwrap_or_else(|_| request.output_tokens());
    let answer_headroom = output_tokens.saturating_add(ANSWER_STEP_OVERHEAD_TOKENS);
    if room < answer_headroom {
        tracing::info!(
            subject,
            room,
            output_tokens,
            "Window cannot hold a draft beside the answer; answering in one step"
        );
        return None;
    }
    let mut draft_request = draft_request.leaving_room(answer_headroom);
    let key = DRAFT_CHECKPOINT_POLICY.key(sha256_hex(
        json!({"model":llm.model_name(),"system":draft_request.instructions(),"prompt":prompt})
            .to_string(),
    ));
    // Route both Step 1 and Step 2 to the same slot. Inside a lesson job the
    // key is the course's, so every reason-first call of the job returns to
    // the slot that holds the course's sources.
    draft_request.call.cache_key = lesson_progress::cache_key().or_else(|| Some(key.clone()));
    Some(DraftPlan {
        subject,
        paragraph,
        request: draft_request,
        prompt,
        key,
    })
}

/// A draft and the step that answers from it.
struct Drafted<'a> {
    subject: &'a str,
    answer_step: GroundedRequest,
    key: String,
    tokens: usize,
    reused: bool,
}

/// Executes a planned two-step draft; `None` when the draft does not fit or was empty.
async fn run_draft<'a>(
    llm: &dyn LLMPort,
    request: &GroundedRequest,
    plan: DraftPlan<'a>,
    progress: Option<&OutlineProgress>,
    by: DraftBy<'_>,
) -> Result<Option<Drafted<'a>>> {
    let subject = plan.subject;
    let saved = lesson_drafts::checkpoint(&plan.key)
        .await?
        .and_then(|value| {
            value
                .get("draft")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let reused = saved.is_some();
    let draft = match saved {
        Some(draft) => {
            lesson_progress::stage(format!(
                "Reusing the saved draft of {subject} (step 1 of 2)"
            ));
            draft
        }
        None => {
            lesson_progress::stage(format!("Working through {subject} in prose (step 1 of 2)"));
            let Some(text) = write_draft(llm, &plan, progress, by).await? else {
                return Ok(None);
            };
            lesson_drafts::record_checkpoint(&plan.key, json!({ "draft": text })).await?;
            text
        }
    };

    let tokens = llm.count_tokens(&draft);
    let mut answer_step =
        request.answer_step(&plan.paragraph, &answer_step_task(), &plan.prompt, &draft);
    answer_step.call.cache_key = plan.request.call.cache_key.clone();
    if !model_call::fits(llm, &answer_step).await {
        // The draft was capped in the model's own tokens, but it can still
        // measure over beside the task, by the backend's count or, where it
        // cannot count, by an estimate that can come out larger. The one-step
        // call needs no room for a draft.
        tracing::warn!(
            subject,
            draft_tokens = tokens,
            "Draft does not fit beside the answer; answering in one step"
        );
        return Ok(None);
    }
    Ok(Some(Drafted {
        subject,
        answer_step,
        key: plan.key,
        tokens,
        reused,
    }))
}

/// The prose of a draft written now, or `None` when the model gave no usable draft.
async fn write_draft(
    llm: &dyn LLMPort,
    plan: &DraftPlan<'_>,
    progress: Option<&OutlineProgress>,
    by: DraftBy<'_>,
) -> Result<Option<String>> {
    let subject = plan.subject;
    // A declined or cut-off draft is no draft: the one-step request
    // asks for no prose of its own and may still be answered.
    let written = match by {
        #[cfg(test)]
        DraftBy::Call(call) => {
            let draft_call = call.draft();
            let writing = Learning {
                call: &draft_call,
                progress,
                step: Step::Draft,
            };
            answer(llm, &draft_call, &writing, plan.request.clone(), |text| {
                Ok(text.to_owned())
            })
            .await
        }
        DraftBy::Steps => written_in_steps(llm, plan, progress).await,
        #[cfg(not(test))]
        DraftBy::_Marker(_) => unreachable!(),
    };
    match written {
        Ok(text) if !text.trim().is_empty() => Ok(Some(text)),
        Ok(_) => {
            tracing::warn!(
                subject,
                "Draft step returned no text; answering in one step"
            );
            Ok(None)
        }
        Err(error) if ErrorClass::of(&error) == ErrorClass::Unusable => {
            tracing::warn!(subject, %error, "Draft step was unusable; answering in one step");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// A draft sent as plain steps, once more with twice the room after a cut-off
/// when not already filling the Step-2-fitting window; keeps non-empty
/// cut-off drafts so Step 2 can complete them from the task.
async fn written_in_steps(
    llm: &dyn LLMPort,
    plan: &DraftPlan<'_>,
    progress: Option<&OutlineProgress>,
) -> Result<String> {
    let fills = fills_window(progress, &plan.request);
    let request = plan.request.filling_window(fills);
    let mut output = send_step(llm, request.clone(), progress, Step::Draft).await?;
    if matches!(output.finish(), Finish::CutOff) && !fills {
        let larger = request.larger(2);
        if model_call::fits(llm, &larger).await {
            output = send_step(llm, larger, progress, Step::Draft).await?;
        }
    }
    Ok(match output.finish() {
        Finish::Complete => output.text,
        Finish::CutOff if !output.text.trim().is_empty() => output.text,
        _ => String::new(),
    })
}

/// What the learner is told while the answer step turns a draft into the answer.
fn structuring(subject: &str, draft_tokens: usize) -> String {
    format!("Structuring {subject} from a {draft_tokens}-token draft (step 2 of 2)")
}

/// The log line of a two-step call that has been answered.
fn two_step_completed(subject: &str, draft_reused: bool, draft_tokens: usize) {
    tracing::info!(
        subject,
        draft_reused,
        draft_tokens,
        "Learning two-step call completed"
    );
}

/// How learning sends a request of the answer layer: drafted first when `reasoning` says so, streamed to
/// the running progress.
pub(crate) struct Asking<'a> {
    pub progress: Option<&'a OutlineProgress>,
    pub reasoning: Option<ReasonFirst<'a>>,
}

impl Asking<'_> {
    /// `request` sent as `step`, given the room the step's answer may take.
    async fn step(
        &self,
        llm: &dyn LLMPort,
        request: GroundedRequest,
        step: Step,
    ) -> Result<ask::Sent> {
        let request = request.filling_window(fills_window(self.progress, &request));
        let output = send_step(llm, request.clone(), self.progress, step).await?;
        Ok(ask::Sent::of(request, output))
    }
}

#[async_trait::async_trait]
impl ask::Transport for Asking<'_> {
    async fn send(&self, llm: &dyn LLMPort, mut request: GroundedRequest) -> Result<ask::Sent> {
        let drafted = match reasoning_for(llm, &request, self.reasoning) {
            Reasoning::Draft(plan) => {
                match run_draft(llm, &request, *plan, self.progress, DraftBy::Steps).await? {
                    Some(drafted) => drafted,
                    None => return self.step(llm, request, Step::Direct).await,
                }
            }
            Reasoning::Native => {
                enable_native_thinking(&mut request);
                return self.step(llm, request, Step::Direct).await;
            }
            Reasoning::Direct => return self.step(llm, request, Step::Direct).await,
        };
        lesson_progress::stage(structuring(drafted.subject, drafted.tokens));
        let sent = match self.step(llm, drafted.answer_step, Step::Answer).await {
            Ok(sent) => sent,
            Err(error) => {
                discard_draft_on(&drafted.key, &error).await?;
                return Err(error);
            }
        };
        two_step_completed(drafted.subject, drafted.reused, drafted.tokens);
        Ok(sent)
    }

    async fn follow(&self, llm: &dyn LLMPort, step: ask::Followup) -> Result<ask::Sent> {
        lesson_progress::stage("The model's answer left something open; asking once more.");
        let request = step.into_request();
        let output = send_step(llm, request.clone(), self.progress, Step::Followup).await?;
        Ok(ask::Sent::of(request, output))
    }

    async fn unanswered(&self, llm: &dyn LLMPort, request: &GroundedRequest) -> Result<()> {
        if let Reasoning::Draft(plan) = reasoning_for(llm, request, self.reasoning) {
            lesson_drafts::record_checkpoint(&plan.key, Value::Null).await?;
        }
        Ok(())
    }
}

/// The learning side of one model call: sends a grounded request, streams its
/// text to the running progress, and builds the request that asks again.
#[cfg(test)]
struct Learning<'a> {
    call: &'a ContractCall,
    progress: Option<&'a OutlineProgress>,
    step: Step,
}

#[cfg(test)]
impl Learning<'_> {
    /// The refusal for a correction `restated` that the window cannot hold: for
    /// a packer's call, with the size the planner measured; otherwise the
    /// answer's own refusal.
    async fn too_large(
        &self,
        llm: &dyn LLMPort,
        restated: &GroundedRequest,
        reason: &str,
    ) -> AppError {
        let size = match grounded_generation::measure(llm, restated).await {
            Ok(measured) => Some((measured.prompt_tokens, measured.exact)),
            Err(error) => error.overflow().map(|overflow| (overflow.required, false)),
        };
        let window = llm.max_context_tokens();
        tracing::warn!(
            step = self.step.name(),
            reason,
            prompt_tokens = size.map(|(tokens, _)| tokens),
            counted_exactly = size.map(|(_, exact)| exact),
            window,
            "A refused answer cannot be asked for again within the window"
        );
        let Some((prompt_tokens, counted_exactly)) = size.filter(|_| model_call::sent_by_packer())
        else {
            return AppError::ModelAnswerUnusable(reason.to_owned());
        };
        let counted = if counted_exactly {
            "counted exactly"
        } else {
            "estimated"
        };
        AppError::PromptExceedsWindow {
            prompt_tokens,
            window,
            counted_exactly,
            message: format!(
                "The model's answer could not be used: {reason} Asking again with that reason needs a prompt of {prompt_tokens} tokens ({counted}), which does not fit the configured context window of {window}."
            ),
        }
    }
}

#[cfg(test)]
#[async_trait::async_trait]
impl Transport for Learning<'_> {
    type Request = GroundedRequest;

    async fn send(
        &self,
        llm: &dyn LLMPort,
        request: &GroundedRequest,
    ) -> Result<CompletionResponse> {
        let request = request.filling_window(fills_window(self.progress, request));
        let output = send_step(&tagged(llm, self.call), request, self.progress, self.step).await?;
        Ok(CompletionResponse {
            text: output.text,
            input_tokens: output.input_tokens,
            output_tokens: output.output_tokens,
            finish_reason: output.finish_reason,
            ..Default::default()
        })
    }

    /// The refused answer continues the request, so the server reads the
    /// opening it has just read; a task that nearly fills the window is sent
    /// again with the reason instead.
    async fn correction(
        &self,
        llm: &dyn LLMPort,
        request: &GroundedRequest,
        previous: &CompletionResponse,
        refusal: &str,
    ) -> Result<GroundedRequest> {
        let continued = reask(request.clone(), &previous.text, refusal);
        let restated = restate(request.clone(), refusal);
        let again = if model_call::fits(llm, &continued).await {
            continued
        } else if model_call::fits(llm, &restated).await {
            restated
        } else {
            return Err(self.too_large(llm, &restated, refusal).await);
        };
        tracing::warn!(
            step = self.step.name(),
            refusal,
            "The model's answer could not be used; asking once more"
        );
        lesson_progress::stage("The model's answer could not be used; asking once more.");
        Ok(again)
    }

    /// An answer cut off at its output reservation is asked for once more with
    /// the reservation doubled; when it already had the whole window or the
    /// doubled request does not fit, the call ends cut off.
    async fn cut_off(
        &self,
        llm: &dyn LLMPort,
        request: &GroundedRequest,
    ) -> CutOffRemedy<GroundedRequest> {
        if fills_window(self.progress, request) {
            return CutOffRemedy::Stop;
        }
        let larger = request.larger(2);
        if !model_call::fits(llm, &larger).await {
            return CutOffRemedy::Stop;
        }
        tracing::warn!(
            step = self.step.name(),
            output_tokens = request.output_tokens(),
            "An answer reached its output limit; asking once more with twice the room"
        );
        CutOffRemedy::Larger(larger)
    }
}

/// `request` continued with the answer it drew and a request to answer again.
/// Learning requests carry their whole user message in `task`, so moving it
/// into the history keeps every message the first request sent.
#[cfg(test)]
pub(crate) fn reask(request: GroundedRequest, rejected: &str, reason: &str) -> GroundedRequest {
    request.corrected(
        rejected,
        &format!("{CORRECTION_LEAD} {reason} Answer the same task again, fixing that."),
    )
}

/// `request` sent again with `reason` added to its task, for a window too
/// full to carry the refused answer as well.
#[cfg(test)]
fn restate(request: GroundedRequest, reason: &str) -> GroundedRequest {
    request.restated(&format!("{RESTATE} {reason}"))
}

/// Whether a step's answer may take the whole room the window leaves (minus any
/// headroom reserved for a follow-up step, such as Step 2 after a draft).
fn fills_window(progress: Option<&OutlineProgress>, request: &GroundedRequest) -> bool {
    request.output_fills_window() || progress.is_some() || lesson_progress::active()
}

/// Send one learning request, streaming its text to whichever progress the
/// call runs under.
async fn send_step(
    llm: &dyn LLMPort,
    mut request: GroundedRequest,
    progress: Option<&OutlineProgress>,
    step: Step,
) -> Result<GroundedOutput> {
    // The output estimate reserves space when selecting sources; it is not a
    // generation ceiling for streamed work. Reasoning models spend output
    // tokens before emitting JSON, so those calls let the answer take the
    // window the prompt leaves (for a draft, minus the headroom Step 2 needs
    // to carry it), still clamped to the user's configured output limit and
    // its provider-specific budget.
    let lesson_progress = lesson_progress::active();
    let unbounded = progress.is_some() || lesson_progress || request.output_fills_window();
    if request.call.cache_key.is_none() {
        request.call.cache_key = lesson_progress::cache_key();
    }
    let _model_call = lesson_progress.then(lesson_progress::request);
    let receive = |text: String| {
        if let Some(progress) = progress {
            progress.received(&text);
        }
        if lesson_progress {
            lesson_progress::received(&text);
        }
        Ok(())
    };
    // Partial structured output is not published or parsed. The adapter can
    // discard it and retry a broken connection, while the progress counter
    // resets for the replacement response.
    let retry = |attempt: usize| {
        lesson_progress::model_retry(attempt);
        Ok(())
    };
    let streaming = Streaming {
        on_text: &receive,
        on_retry: if lesson_progress { Some(&retry) } else { None },
    };
    // A slow model is not a failed model: no learning call has an
    // elapsed-time deadline (see `model_call`).
    let response = model_call::send_tagged(
        llm,
        request,
        unbounded.then_some(&streaming),
        model_call::TooLarge::Window(MATERIAL_DOES_NOT_FIT),
    )
    .await?;
    tracing::info!(
        stage = ?progress.map(|value| value.snapshot().stage),
        lesson = ?lesson_drafts::lesson_id(),
        work = ?lesson_progress::current_stage(),
        step = step.name(),
        input_tokens = response.input_tokens,
        output_tokens = response.output_tokens,
        finish_reason = %response.finish_reason,
        "Learning model request completed"
    );
    Ok(response)
}

/// What the test fixtures answer a draft step with.
#[cfg(test)]
pub(crate) const FIXTURE_DRAFT: &str = "Fixture draft: the task worked through in prose.";

/// Whether `request` is the prose step of a two-step call.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn is_draft_request(
    request: &lattice_core::application::ports::llm_port::CompletionRequest,
) -> bool {
    request.schema().is_none()
        && messages(request, "system").any(|content| content.contains(TWO_STEPS))
}

/// The system and user text of the task behind `request`: for either step of
/// a two-step call, or a request asking again, what the one-step call would
/// have sent. Fixtures that
/// answer a task by its prompt then answer both forms alike.
#[cfg(test)]
pub(crate) fn task_messages(
    request: &lattice_core::application::ports::llm_port::CompletionRequest,
) -> (&str, &str) {
    let system = messages(request, "system").next().unwrap_or("");
    let system = system
        .split_once(&format!("\n\n{TWO_STEPS}"))
        .map_or(system, |(task, _)| task);
    let answer_step = answer_step_task();
    let user = messages(request, "user")
        .filter(|content| *content != answer_step && !content.starts_with(CORRECTION_LEAD))
        .last();
    (system, user.unwrap_or(""))
}

/// The latest thing `request` asks: its task, or what a request asking again says after it.
#[cfg(test)]
pub(crate) fn latest_ask(
    request: &lattice_core::application::ports::llm_port::CompletionRequest,
) -> &str {
    let answer_step = answer_step_task();
    messages(request, "user")
        .find(|content| *content != answer_step && !content.starts_with(CORRECTION_LEAD))
        .unwrap_or("")
}

/// Contents of `role`'s messages, last first.
#[cfg(any(test, feature = "test-support"))]
fn messages<'a>(
    request: &'a lattice_core::application::ports::llm_port::CompletionRequest,
    role: &'a str,
) -> impl Iterator<Item = &'a str> + 'a {
    request
        .input()
        .iter()
        .rev()
        .filter_map(move |item| match item {
            lattice_core::application::ports::llm_port::CompletionInput::Message {
                role: candidate,
                content,
            } if candidate == role => Some(content.as_str()),
            _ => None,
        })
}

#[cfg(test)]
#[path = "structured_call_tests.rs"]
mod tests;
