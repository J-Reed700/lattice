//! Asking: one driver, one settlement rule.
//!
//! Three owners, and no decision made twice. A [`Transport`] sends one request
//! and reports how the reply ended; it decides nothing. This module decides
//! everything about an answer: whether it was read, what is unanswered,
//! whether a correction is due, whether to send larger, fewer or again, and
//! how each item settles. A refusal about content comes from two places only,
//! each speaking about one statement: core's check that the text a contract
//! declares for a person repeats no name the request showed, and the
//! contract's own `accept`.
//!
//! `Err` is a fault of sending: an outage, a cancellation. Nothing about an
//! answer's content is an `Err`.

use async_trait::async_trait;

use super::request::GroundedRequest;
use super::shape::{Ended, FieldError, Found, Listed, PerItem, Schema, Shape, Single, Written};
use super::shown::{Kind, Picked, Scope, Showing};
use super::{tagged, Contract, ContractCall};
use crate::application::ports::llm_port::{Finish, ImagePart, LLMPort};
use crate::application::services::grounded_generation::{
    CallOptions, EvidencePassage, EvidenceSelection, GroundedGenerationError, GroundedOutput,
    HistoryItem,
};
use crate::shared::error::{AppError, Result};

#[cfg(test)]
pub(super) use super::shape::Held;
#[cfg(test)]
pub(super) use crate::application::services::grounded_generation;
#[cfg(test)]
use crate::application::services::grounded_generation::fits;
#[cfg(test)]
pub(super) use crate::shared::error::ErrorClass;
#[cfg(test)]
pub(super) use diagnostics::{CUT_OFF, NOT_READ, UNPLACED};
#[cfg(test)]
use fitting::render;

pub use super::shape::{Settled, Why};
pub use diagnostics::failed;
pub use each::{ask_each, Entry};
pub use fitting::{leaves_least_room, room};
pub use transport::{Metered, Plain};

use diagnostics::{alone, reason, told, trace, AloneSettle, Correction};
use fitting::{fitted, render_validated, request_of, Fit};
use round::{run_round, RoundRequest, Settle};

mod diagnostics;
mod each;
mod fitting;
mod round;
mod ruling;
mod schema_validation;
#[cfg(test)]
mod tests;
mod transport;

/// A contract whose answer has a shape. A contract gains this when it moves
/// off the closure form of `answer()`.
pub trait Answered: Contract {
    /// The only definition of this call's schema and reading.
    type Answer: Shape;
    /// What an item unanswered even alone does.
    const ALONE: Alone;

    /// What the request says for `input`. Whatever the answer may point at is
    /// shown through `showing`; context the model only reads is written plainly.
    fn says(input: &Self::Input, showing: &mut Showing<'_>) -> Result<Says>;

    /// The text of `statement` that a person reads, apart from the fields that
    /// point at what the request showed. Core refuses a statement whose such
    /// text writes a name the request showed, before [`accept`](Self::accept)
    /// rules on it. None by default.
    fn prose(_statement: &<Self::Answer as Shape>::Statement) -> Vec<&str> {
        Vec::new()
    }

    /// Rules on what the model authored. A statement arrives with its
    /// pointers already resolved to the app's own values, so there is no
    /// written id left to compare.
    fn accept(
        _input: &Self::Input,
        _statement: &<Self::Answer as Shape>::Statement,
    ) -> std::result::Result<(), Refusal> {
        Ok(())
    }

    /// [`accept`](Self::accept) for one entry of a per-item answer, given the item the entry is about.
    fn accept_for(
        input: &Self::Input,
        _of: &Picked<<Self::Answer as PerItem>::Item>,
        statement: &<Self::Answer as Shape>::Statement,
    ) -> std::result::Result<(), Refusal>
    where
        Self::Answer: PerItem,
    {
        Self::accept(input, statement)
    }

    /// `input` holding only the opening of its material that `room` tokens
    /// hold, for a contract whose request carries material the window may not
    /// hold whole ([`Packed`](super::packed::Packed)). `None`: it carries none.
    fn within(_input: &Self::Input, _room: usize) -> Option<Self::Input> {
        None
    }

    /// The tokens of room, by the planner's own count, that the request must
    /// leave for the material [`within`](Self::within) cuts: the least that is
    /// worth asking with. A request that finds less is not sent. [`ask`], and
    /// an item [`ask_each`] asks alone, then fail with
    /// [`AppError::WindowTooSmall`], whatever [`ALONE`](Self::ALONE) says;
    /// [`ask_new`] fails so only while nothing it asked stands, and after that
    /// ends with what stands; [`ask_each`] asks a batch in halves. Zero asks
    /// with whatever room there is, none included.
    /// Optional schema computed dynamically from `input` when the contract's
    /// shape is [`RawJson`](super::shape::RawJson).
    fn dynamic_schema(_input: &Self::Input) -> Option<Schema> {
        None
    }

    fn least_room(_llm: &dyn LLMPort, _input: &Self::Input) -> usize {
        0
    }
}

/// What an item that stays unanswered alone does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alone {
    /// It stays open, and the feature's own type says what that means.
    Pending,
    /// The answer is the operation's product: without it the operation fails.
    Fails,
}

/// Why `accept` refuses what the model authored, in words the correction tells the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

/// What a request says, but for the answer's schema, which the shape supplies.
#[derive(Debug, Clone)]
pub struct Says {
    /// The system message.
    pub instructions: String,
    /// What the model is asked to do, written before the evidence.
    pub task: String,
    /// Written on the line above the evidence. May be empty.
    pub evidence_heading: String,
    pub evidence: Vec<EvidencePassage>,
    pub selection: EvidenceSelection,
    /// Written after the evidence. May be empty.
    pub closing: String,
    /// Sent whole ahead of the task.
    pub history: Vec<HistoryItem>,
    /// Images attached to the user message when calling a vision-capable model.
    pub images: Vec<ImagePart>,
    /// The output room the answer is promised. Zero takes the planner's default.
    pub output_tokens: usize,
    pub output_fills_window: bool,
}

impl Says {
    pub fn new(instructions: impl Into<String>, task: impl Into<String>) -> Self {
        Self {
            instructions: instructions.into(),
            task: task.into(),
            evidence_heading: String::new(),
            evidence: Vec::new(),
            selection: EvidenceSelection::All,
            closing: String::new(),
            history: Vec::new(),
            images: Vec::new(),
            output_tokens: 0,
            output_fills_window: false,
        }
    }

    /// The output room the answer is promised.
    pub fn with_output_tokens(self, output_tokens: usize) -> Self {
        Self {
            output_tokens,
            ..self
        }
    }

    /// The request for an answer in prose, or one built only to measure the
    /// room it leaves. An answer with a shape is asked for with [`ask`].
    pub fn in_prose(self, call: CallOptions) -> GroundedRequest {
        request_of(self, None, call)
    }
}

/// The sends of a reply and the tokens the model reported for them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub sends: u64,
    pub input: u64,
    pub output: u64,
}

/// A reply and the step it answers.
#[derive(Debug, Clone)]
pub struct Sent {
    /// The step the reply answers: the request, or for a transport that drafts first, its answer step.
    pub request: GroundedRequest,
    pub text: String,
    pub finish: Finish,
    pub usage: Usage,
    /// First-token log-probabilities when requested via `CallOptions::want_logprobs`.
    pub first_token_logprobs: Option<Vec<(String, f32)>>,
}

impl Sent {
    /// `output` as the reply to `request`.
    pub fn of(request: GroundedRequest, output: GroundedOutput) -> Self {
        let finish = output.finish();
        let usage = Usage {
            sends: 1,
            input: output.input_tokens,
            output: output.output_tokens,
        };
        Self {
            request,
            text: output.text,
            finish,
            usage,
            first_token_logprobs: output.first_token_logprobs,
        }
    }
}

/// One step derived from a reply: the step it answers with more room, or
/// that step's conversation continued by a correction. Only the driver makes
/// one, and a transport sends it as it is.
#[derive(Debug, Clone)]
pub struct Followup(GroundedRequest);

impl Followup {
    pub fn request(&self) -> &GroundedRequest {
        &self.0
    }

    pub fn into_request(self) -> GroundedRequest {
        self.0
    }
}

/// How a request is sent. It never builds a request: it receives one and
/// derives the steps of its protocol through the request's own methods.
#[async_trait]
pub trait Transport: Sync {
    /// Sends `request` by this transport's protocol.
    async fn send(&self, llm: &dyn LLMPort, request: GroundedRequest) -> Result<Sent>;

    /// Sends `step` as the one request it is: the protocol that led to the
    /// reply it derives from is not run again.
    async fn follow(&self, llm: &dyn LLMPort, step: Followup) -> Result<Sent>;

    /// Told that the answer to `request`, with its follow-ups, left something
    /// unanswered. A transport that keeps work between its steps lets it go
    /// here, so that `request` asked again is not answered from it.
    async fn unanswered(&self, _llm: &dyn LLMPort, _request: &GroundedRequest) -> Result<()> {
        Ok(())
    }
}

/// The error of a send that failed. A request the app built and the planner
/// refuses does not fit the window.
pub fn send_error(error: GroundedGenerationError) -> AppError {
    match error {
        GroundedGenerationError::Budget(error) => AppError::WindowTooSmall(error.to_string()),
        GroundedGenerationError::Model(error) => error,
    }
}

/// Asks about the call's one subject. One larger send if the answer was cut
/// off and the backend has room, then one correction, then it settles.
pub async fn ask<C>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    scope: &mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<Settled<<C::Answer as Shape>::Statement>>
where
    C: Answered,
    C::Answer: Single,
{
    let cut = match fitted::<C>(llm, scope, input, call).await? {
        Fit::Unpacked => None,
        Fit::Cut(cut) => Some(cut),
        Fit::Short(short) => return Err(short.refusal(llm)),
    };
    let input = cut.as_ref().unwrap_or(input);
    let contract = ContractCall::of::<C>(input)?;
    let tagging = tagged(llm, &contract);
    let llm: &dyn LLMPort = &tagging;
    let (showing, request, validation_schema) = render_validated::<C>(llm, scope, input, call)?;
    let read = |sent: &Sent| match <C::Answer as Single>::read(&written(sent), &showing) {
        Settled::Answered(statement) => Settled::Answered(((), statement)),
        Settled::Unanswered(why) => Settled::Unanswered(why),
    };
    let diagnose = |sent: &Sent| <C::Answer as Single>::diagnose(&written(sent), &showing);
    let accept = |_: &(), statement: &Statement<C>| ruling::rule::<C>(input, &showing, statement);
    let settled = alone::<C, (), _, _, _>(
        llm,
        transport,
        RoundRequest {
            request,
            validation_schema,
            handle: String::new(),
            corrected: false,
        },
        AloneSettle {
            handle: "",
            read,
            diagnose,
            accept,
        },
    )
    .await?;
    Ok(match settled {
        Settled::Answered(((), statement)) => Settled::Answered(statement),
        Settled::Unanswered(why) => Settled::Unanswered(why),
    })
}

/// Sends one request for `C` without a larger-send or correction round-trip,
/// for latency-bounded interactive fallbacks where a single reply settles the
/// call.
pub async fn ask_once<C>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    scope: &mut Scope,
    input: &C::Input,
    call: &CallOptions,
) -> Result<Settled<<C::Answer as Shape>::Statement>>
where
    C: Answered,
    C::Answer: Single,
{
    let cut = match fitted::<C>(llm, scope, input, call).await? {
        Fit::Unpacked => None,
        Fit::Cut(cut) => Some(cut),
        Fit::Short(short) => return Err(short.refusal(llm)),
    };
    let input = cut.as_ref().unwrap_or(input);
    let contract = ContractCall::of::<C>(input)?;
    let tagging = tagged(llm, &contract);
    let llm: &dyn LLMPort = &tagging;
    let (showing, request, _) = render_validated::<C>(llm, scope, input, call)?;
    let sent = transport.send(llm, request).await?;
    let settled = match <C::Answer as Single>::read(&written(&sent), &showing) {
        Settled::Answered(statement) => match ruling::rule::<C>(input, &showing, &statement) {
            Ok(()) => Settled::Answered(statement),
            Err(Refusal(why)) => Settled::Unanswered(Why::Refused(why)),
        },
        Settled::Unanswered(why) => Settled::Unanswered(why),
    };
    if let Settled::Unanswered(why) = &settled {
        trace::<C>("", reason(why));
        if C::ALONE == Alone::Fails {
            return Err(failed(why));
        }
    }
    Ok(settled)
}

/// Asks for new things with `input`. Each item that closed stands, also in an
/// answer cut off after it; an item `accept` refuses is left out and traced.
/// An answer whose items were all left out, with nothing standing, is unanswered.
/// After an answer that was not read to its end, `rest_for` is given what
/// stands so far and returns the input that asks for the rest, or `None` to stop.
/// A request for the rest that leaves less than [`Answered::least_room`] is
/// not sent: the ask ends with what stands, the rest unanswered for want of
/// room ([`Why::NoRoom`]).
pub async fn ask_new<C>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    scope: &mut Scope,
    mut input: C::Input,
    rest_for: impl Fn(&[<C::Answer as Shape>::Statement]) -> Option<C::Input> + Send + Sync,
    call: &CallOptions,
) -> Result<Found<<C::Answer as Shape>::Statement>>
where
    C: Answered,
    C::Answer: Listed,
{
    let mut standing: Vec<Statement<C>> = Vec::new();
    let mut left_out = 0;
    loop {
        match fitted::<C>(llm, scope, &input, call).await? {
            Fit::Unpacked => {}
            Fit::Cut(cut) => input = cut,
            Fit::Short(_) if !standing.is_empty() => {
                return found::<C>(standing, Some(Why::NoRoom), left_out);
            }
            Fit::Short(short) => return Err(short.refusal(llm)),
        }
        let contract = ContractCall::of::<C>(&input)?;
        let tagging = tagged(llm, &contract);
        let llm: &dyn LLMPort = &tagging;
        let (showing, request, validation_schema) =
            render_validated::<C>(llm, scope, &input, call)?;
        let round = RoundRequest {
            request,
            validation_schema,
            handle: String::new(),
            corrected: false,
        };
        let mut settlement = NewSettle::<C> {
            input: &input,
            showing: &showing,
            standing: &mut standing,
            left_out: &mut left_out,
        };
        let Round { rest, added, .. } =
            run_round::<C, _>(llm, transport, round, &mut settlement).await?;
        if rest.is_none() || added == 0 {
            return found::<C>(standing, rest, left_out);
        }
        match rest_for(&standing) {
            Some(next) => input = next,
            None => return found::<C>(standing, rest, left_out),
        }
    }
}

/// A reply for new things, and what it added.
struct Round {
    sent: Option<Sent>,
    rest: Option<Why>,
    added: usize,
}

struct NewSettle<'a, 's, C: Answered> {
    input: &'a C::Input,
    showing: &'a Showing<'s>,
    standing: &'a mut Vec<Statement<C>>,
    left_out: &'a mut usize,
}

impl<C> Settle<C> for NewSettle<'_, '_, C>
where
    C: Answered,
    C::Answer: Listed,
{
    type Outcome = Round;

    const TRACE_UNANSWERED: bool = false;

    fn settle(&mut self, sent: Sent) -> Self::Outcome {
        new_round::<C>(self.input, sent, self.showing, self.standing, self.left_out)
    }

    fn cut_off(&mut self, sent: Sent) -> Self::Outcome {
        Round {
            sent: Some(sent),
            rest: Some(Why::CutOff),
            added: 0,
        }
    }

    fn no_room(&mut self) -> Self::Outcome {
        Round {
            sent: None,
            rest: Some(Why::NoRoom),
            added: 0,
        }
    }

    fn cut_off_sent<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Sent> {
        (outcome.added == 0 && outcome.rest == Some(Why::CutOff))
            .then_some(outcome.sent.as_ref())
            .flatten()
    }

    fn correction_due<'a>(&self, outcome: &'a Self::Outcome) -> Option<(&'a Sent, Correction)> {
        if outcome.added != 0 || !self.standing.is_empty() {
            return None;
        }
        let sent = outcome.sent.as_ref()?;
        let correction = outcome.rest.as_ref().and_then(|why| told(why, ""))?;
        Some((sent, correction))
    }

    fn diagnose(&self, sent: &Sent) -> Vec<FieldError> {
        <C::Answer as Listed>::diagnose(&written(sent), self.showing)
    }

    fn unanswered<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Why> {
        outcome.rest.as_ref()
    }
}

/// Appends to `standing` every item of the reply `sent` that `accept` takes.
/// A reply read to its end that held items and leaves nothing standing is
/// unanswered: for the first refusal's reason, or as not read.
fn new_round<C>(
    input: &C::Input,
    sent: Sent,
    showing: &Showing<'_>,
    standing: &mut Vec<Statement<C>>,
    left_out: &mut usize,
) -> Round
where
    C: Answered,
    C::Answer: Listed,
{
    let Found {
        items,
        rest,
        left_out: unread,
        unread_why,
    } = <C::Answer as Listed>::read(&written(&sent), showing);
    *left_out += unread;
    let before = standing.len();
    let mut refusal = None;
    for statement in items {
        match ruling::rule::<C>(input, showing, &statement) {
            Ok(()) => standing.push(statement),
            Err(Refusal(why)) => {
                *left_out += 1;
                trace::<C>("", "refused");
                if refusal.is_none() {
                    refusal = Some(why);
                }
            }
        }
    }
    let added = standing.len().saturating_sub(before);
    let rest = match rest {
        None if standing.is_empty() && (unread > 0 || refusal.is_some()) => {
            let unread_why = unread_why.unwrap_or(Why::NotRead);
            Some(refusal.map_or(unread_why, Why::Refused))
        }
        rest => rest,
    };
    Round {
        sent: Some(sent),
        rest,
        added,
    }
}

/// What `ask_new` returns: an outcome with no item whose answer never ended fails when [`Alone::Fails`].
fn found<C: Answered>(
    items: Vec<Statement<C>>,
    rest: Option<Why>,
    left_out: usize,
) -> Result<Found<Statement<C>>> {
    if let Some(why) = &rest {
        if !matches!(why, Why::Refused(_)) {
            trace::<C>("", reason(why));
        }
        if items.is_empty() && C::ALONE == Alone::Fails {
            return Err(failed(why));
        }
    }
    Ok(Found {
        items,
        rest,
        left_out,
        unread_why: None,
    })
}

type Statement<C> = <<C as Answered>::Answer as Shape>::Statement;

fn ended(finish: Finish) -> Ended {
    match finish {
        Finish::Complete => Ended::Complete,
        Finish::CutOff | Finish::Filtered => Ended::CutOff,
        Finish::Declined => Ended::Declined,
    }
}

fn written(sent: &Sent) -> Written<'_> {
    Written {
        text: &sent.text,
        ended: ended(sent.finish),
        first_token_logprobs: sent.first_token_logprobs.as_deref(),
    }
}

/// The written handle `showing` gives `item`; `None` when it shows none.
fn handle_of<K: Kind>(showing: &Showing<'_>, item: &K) -> Option<String> {
    showing.handle(item).map(|handle| handle.written())
}
