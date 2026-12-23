//! Learning's structured model calls. Every generator sends its strict-JSON
//! request through the grounded-generation service, which divides the model's
//! window; a generator states only its answer reservation, priority and
//! schema. Material is fitted, not refused: [`fit_room`] measures a request
//! and shrinks its room until it fits, and [`send_fitted`] also shrinks on a
//! size refusal. No learning call has a wall-clock limit; stall detection, the
//! output reservation and cancellation end calls instead.

use std::future::Future;

use lattice_core::application::ports::llm_port::ANSWER_EFFORT;
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::grounded_generation::{
    self, CallOptions, GroundedGenerationError, GroundedOutput, GroundedRequest, Measured,
    Streaming,
};
use lattice_core::application::services::model_contract::legacy;
#[cfg(test)]
use lattice_core::application::services::model_contract::{tagged, ContractCall};
pub use lattice_core::shared::error::ErrorClass;
use lattice_core::shared::error::{AppError, Result};

tokio::task_local! {
    /// Set while a packer's call runs: a size refusal there makes it send less.
    pub(crate) static PACKED: ();
}

/// Whether the running call was sent by a packer that sends less on a size refusal.
pub(crate) fn sent_by_packer() -> bool {
    PACKED.try_with(|_| ()).is_ok()
}

/// Whether authoring calls (outline and lesson drafts and their reviews) work
/// through the task in prose before the schema-constrained answer: asking for
/// the format while reasoning costs small models their structured-output
/// accuracy.
pub(crate) const REASON_FIRST_AUTHORING: bool = true;

/// The same for short checks that choose among fixed verdicts. Their answer
/// is a label and a sentence, so a prose step would roughly double their
/// latency for little gain.
pub(crate) const REASON_FIRST_CLASSIFIERS: bool = false;

/// A strict-JSON request: the system instructions, a prompt the model reads
/// whole, and the schema its answer must match. `output_tokens` is the
/// answer's reservation; the planner clamps it to what the model can give.
pub(crate) fn structured(
    system: &str,
    prompt: String,
    schema: serde_json::Value,
    output_tokens: usize,
) -> GroundedRequest {
    let mut request = legacy::grounded(system, prompt);
    let says = legacy::grounded_says(&mut request);
    *says.output_tokens = output_tokens;
    *says.schema = Some(legacy::schema(schema));
    request.call = answer_options();
    request
}

/// The options of a learning call that answers in a structure.
pub(crate) fn answer_options() -> CallOptions {
    CallOptions {
        reasoning_effort: Some(ANSWER_EFFORT.to_owned()),
        ..Default::default()
    }
}

/// The options of a substantive authoring call (course outlines and lessons),
/// which needs balanced reasoning rather than classifier-grade low effort.
pub(crate) fn authoring_options() -> CallOptions {
    CallOptions {
        reasoning_effort: Some("medium".to_owned()),
        ..Default::default()
    }
}

/// What a request the model's window cannot hold fails with.
pub(crate) enum TooLarge<'a> {
    /// Input the learner can shorten: this message, as invalid input.
    Input(&'a str),
    /// Material the learner cannot trim: [`window_too_small`], saying what
    /// does not fit, with the Learning model, its window and the fix.
    Window(&'a str),
}

impl<'a> From<&'a str> for TooLarge<'a> {
    fn from(message: &'a str) -> Self {
        Self::Input(message)
    }
}

/// Send `request` with no elapsed-time limit, tagged with `call`. A request
/// the model's window cannot hold fails as `too_large` says and is never sent.
#[cfg(test)]
pub(crate) async fn send<'a>(
    llm: &dyn LLMPort,
    call: &ContractCall,
    request: GroundedRequest,
    streaming: Option<&Streaming<'_>>,
    too_large: impl Into<TooLarge<'a>>,
) -> Result<GroundedOutput> {
    send_tagged(&tagged(llm, call), request, streaming, too_large).await
}

/// Send `request` with no elapsed-time limit through `llm` as it is, already tagged by its caller.
pub(crate) async fn send_tagged<'a>(
    llm: &dyn LLMPort,
    mut request: GroundedRequest,
    streaming: Option<&Streaming<'_>>,
    too_large: impl Into<TooLarge<'a>>,
) -> Result<GroundedOutput> {
    request.call.time_budget = None;
    request.call.no_time_limit = true;
    let result = match streaming {
        Some(streaming) => grounded_generation::generate_streaming(llm, request, streaming).await,
        None => grounded_generation::generate(llm, request).await,
    };
    result.map_err(|error| match error {
        GroundedGenerationError::Budget(_) => match too_large.into() {
            TooLarge::Input(message) => AppError::InvalidInput(message.into()),
            TooLarge::Window(what) => window_too_small(llm, what),
        },
        GroundedGenerationError::Model(error) => error,
    })
}

/// The refusal for material that does not fit the Learning model's window:
/// `what` says what does not fit, and the message names the model, its
/// window and the fix. Its own error, because the window is a setting, not
/// something the learner typed and not a missing model.
pub(crate) fn window_too_small(llm: &dyn LLMPort, what: &str) -> AppError {
    AppError::WindowTooSmall(format!(
        "{what} in {}'s {}-token context window. Raise your Learning model's context length in Settings → Models & AI → Models & Roles, or choose a Learning model with a larger window",
        llm.model_name(),
        llm.max_context_tokens()
    ))
}

/// Whether the model's window holds `request` as it stands: counted exactly
/// where the backend can count, by the planner's estimate where it cannot.
pub(crate) async fn fits(llm: &dyn LLMPort, request: &GroundedRequest) -> bool {
    grounded_generation::measure(llm, request)
        .await
        .is_ok_and(|measured| measured.fits())
}

/// The room the planner leaves for source material once `request` — the
/// prompt without its sources — and the answer's reservation are paid for,
/// at most `ceiling`. Zero when the request does not fit at all.
pub(crate) fn source_room(llm: &dyn LLMPort, request: &GroundedRequest, ceiling: usize) -> usize {
    grounded_generation::evidence_room(llm, request).map_or(0, |room| room.min(ceiling))
}

/// The room [`fit_room`] settled on and the request built at it. Room zero
/// means the request carries no material: none fits beside the skeleton, or
/// the skeleton itself does not fit.
pub(crate) struct Fit {
    pub room: usize,
    pub request: GroundedRequest,
    /// How `request` measured; `None` when the planner refuses even the
    /// skeleton, so nothing was measured.
    pub measured: Option<Measured>,
}

impl Fit {
    /// Whether `request` fits the window as measured.
    pub fn fits(&self) -> bool {
        self.measured.is_some_and(|measured| measured.fits())
    }
}

/// Builds the request at `room`, measures it, and while it is over the window
/// shrinks the room in proportion and builds again. `room` is in the planner's
/// estimate tokens (see [`source_room`]); `build(0)` is the skeleton, with no
/// material.
#[cfg(test)]
pub(crate) async fn fit_room(
    llm: &dyn LLMPort,
    room: usize,
    build: impl FnMut(usize) -> GroundedRequest,
) -> Fit {
    settle(llm, room, build).await.0
}

/// [`fit_room`], with the skeleton's estimate the shrinking measured from.
async fn settle(
    llm: &dyn LLMPort,
    first: usize,
    mut build: impl FnMut(usize) -> GroundedRequest,
) -> (Fit, usize) {
    let skeleton = build(0);
    // The skeleton's estimate needs no round trip. Material can only be added
    // to a skeleton the estimate leaves room beside.
    let skeleton_tokens = match grounded_generation::estimate(llm, &skeleton) {
        Ok(measured) if measured.estimated < measured.allowed => measured.estimated,
        measured => {
            let fit = Fit {
                room: 0,
                request: skeleton,
                measured: measured.ok(),
            };
            log_fit(first, &fit, 0);
            return (fit, 0);
        }
    };
    let mut room = first;
    let mut counts = 0;
    loop {
        let request = build(room);
        let measured = match grounded_generation::measure(llm, &request).await {
            Ok(measured) => Some(measured),
            Err(error) => {
                tracing::debug!(%error, room, "The planner refuses the request at this room");
                None
            }
        };
        counts += usize::from(measured.is_some_and(|measured| measured.exact));
        let next = match measured {
            Some(measured) if measured.fits() => None,
            Some(measured) => Some(grounded_generation::shrunk(
                room,
                skeleton_tokens,
                &measured,
            )),
            None => Some(room / 2),
        };
        // A request whose estimate is the skeleton's carries no material.
        let empty = measured.is_some_and(|measured| measured.estimated <= skeleton_tokens);
        match next {
            Some(next) if room > 0 => room = next,
            _ => {
                let fit = Fit {
                    room: if empty { 0 } else { room },
                    request,
                    measured,
                };
                log_fit(first, &fit, counts);
                return (fit, skeleton_tokens);
            }
        }
    }
}

fn log_fit(first: usize, fit: &Fit, counts: usize) {
    tracing::info!(
        room = first,
        shrunk_to = fit.room,
        fits = fit.fits(),
        exact = fit.measured.is_some_and(|measured| measured.exact),
        prompt_tokens = fit.measured.map(|measured| measured.prompt_tokens),
        allowed = fit.measured.map(|measured| measured.allowed),
        counts,
        "learning.fit"
    );
}

/// [`fit_room`], then `call` with the request built; a size refusal shrinks
/// the room and calls again (by the refusal's exact count, or by half).
/// `Ok(None)` when no material fits: the site then degrades, never failing for
/// size.
///
/// # Errors
///
/// Whatever `call` fails with, other than a size refusal.
pub(crate) async fn send_fitted<T, F>(
    llm: &dyn LLMPort,
    room: usize,
    mut build: impl FnMut(usize) -> GroundedRequest,
    mut call: impl FnMut(GroundedRequest) -> F,
) -> Result<Option<T>>
where
    F: Future<Output = Result<T>>,
{
    let mut room = room;
    loop {
        let (fit, skeleton_tokens) = settle(llm, room, &mut build).await;
        if fit.room == 0 || !fit.fits() {
            return Ok(None);
        }
        let sent = fit.room;
        let measured = fit.measured;
        room = match PACKED.scope((), call(fit.request)).await {
            Err(AppError::PromptExceedsWindow {
                prompt_tokens,
                counted_exactly,
                ..
            }) => match measured.filter(|_| counted_exactly) {
                Some(measured) => grounded_generation::shrunk(
                    sent,
                    skeleton_tokens,
                    &Measured {
                        prompt_tokens,
                        exact: true,
                        ..measured
                    },
                ),
                None => sent / 2,
            },
            result => return result.map(Some),
        };
        tracing::info!(
            room = sent,
            shrunk_to = room,
            counted_exactly = measured.is_some_and(|measured| measured.exact),
            "learning.fit_refused"
        );
        if room == 0 {
            return Ok(None);
        }
    }
}

#[cfg(test)]
#[path = "model_call_tests.rs"]
mod tests;
