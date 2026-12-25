//! Failure mapping, correction prompts, trace diagnostics, and single-item settlement.

use super::super::shape::{FieldError, PerItem, Rows, Settled, Why};
use super::super::shown::{Kind, Picked, Scope};
use super::super::{tagged, Contract, ContractCall};
use super::fitting::{fitted, render_validated, Fit};
use super::round::{run_round, RoundRequest, Settle};
use super::{
    handle_of, ruling, written, Alone, Answered, Entry, Refusal, Sent, Statement, Transport,
};
use crate::application::ports::llm_port::LLMPort;
use crate::application::services::grounded_generation::CallOptions;
use crate::shared::error::{AppError, Result};

/// The error an operation fails with when the answer that is its product
/// stayed unanswered ([`Alone::Fails`]).
pub fn failed(why: &Why) -> AppError {
    match why {
        Why::CutOff => AppError::AnswerCutOff("The answer was cut off before it ended.".into()),
        Why::NotRead => AppError::ModelAnswerUnusable("The answer could not be read.".into()),
        Why::Missing => {
            AppError::ModelAnswerUnusable("The answer said nothing about what was asked.".into())
        }
        Why::Unplaced => AppError::ModelAnswerUnusable(
            "The answer pointed at something that was not shown.".into(),
        ),
        Why::Contradicted(what) => AppError::ModelAnswerUnusable(what.clone()),
        Why::Declined => AppError::ModelAnswerUnusable("The model declined to answer.".into()),
        Why::Refused(reason) => AppError::ModelAnswerUnusable(reason.clone()),
        Why::NoRoom => AppError::WindowTooSmall(
            "What was asked about, with the material it needs, does not fit in this model's context window".into(),
        ),
    }
}

pub(in crate::application::services::model_contract) const NOT_READ: &str =
    "Your answer could not be read. Answer again in the form asked for.";
pub(in crate::application::services::model_contract) const CUT_OFF: &str =
    "Your answer was cut off before it ended. Answer again, more briefly.";
pub(in crate::application::services::model_contract) const UNPLACED: &str = "Your answer pointed at something that is not shown. Point only at what is shown, by the name it is shown under.";

/// Structured correction directive derived from [`Why`].
pub(super) struct Correction {
    pub told: String,
    pub restate_schema: bool,
    pub is_refusal: bool,
}

/// What a correction tells the model about `why`; `None` when none is due.
pub(super) fn told(why: &Why, handle: &str) -> Option<Correction> {
    match why {
        Why::NotRead => Some(Correction {
            told: NOT_READ.to_owned(),
            restate_schema: true,
            is_refusal: false,
        }),
        Why::Missing if handle.is_empty() => Some(Correction {
            told: NOT_READ.to_owned(),
            restate_schema: true,
            is_refusal: false,
        }),
        Why::CutOff => Some(Correction {
            told: CUT_OFF.to_owned(),
            restate_schema: false,
            is_refusal: false,
        }),
        Why::Missing => Some(Correction {
            told: format!("Your answer said nothing about {handle}. Answer for it."),
            restate_schema: false,
            is_refusal: false,
        }),
        Why::Unplaced => Some(Correction {
            told: UNPLACED.to_owned(),
            restate_schema: false,
            is_refusal: false,
        }),
        Why::Contradicted(what) => Some(Correction {
            told: format!("{} Answer again and say one thing.", sentence(what)),
            restate_schema: false,
            is_refusal: false,
        }),
        Why::Refused(reason) => Some(Correction {
            told: format!("{} Answer again.", sentence(reason)),
            restate_schema: false,
            is_refusal: true,
        }),
        Why::Declined | Why::NoRoom => None,
    }
}

/// `reason` ended with a full stop where it has no end of its own, so what follows it reads as a new sentence.
fn sentence(reason: &str) -> String {
    let reason = reason.trim_end();
    if reason.ends_with(['.', '!', '?']) {
        reason.to_owned()
    } else {
        format!("{reason}.")
    }
}

/// The fixed word a trace event names `why` by.
pub(super) fn reason(why: &Why) -> &'static str {
    match why {
        Why::NotRead => "not_read",
        Why::CutOff => "cut_off",
        Why::Missing => "missing",
        Why::Unplaced => "unplaced",
        Why::Contradicted(_) => "contradicted",
        Why::Declined => "declined",
        Why::Refused(_) => "refused",
        Why::NoRoom => "no_room",
    }
}

pub(super) fn trace<C: Contract>(handle: &str, reason: &'static str) {
    tracing::info!(
        target: "lattice::answers",
        contract = C::ID.as_str(),
        handle = handle,
        reason = reason,
    );
}

/// `sent` read, and the statement `accept` took, if it was answered.
fn settle<C: Answered, P>(
    sent: &Sent,
    handle: &str,
    read: &impl Fn(&Sent) -> Settled<(P, Statement<C>)>,
    accept: &impl Fn(&P, &Statement<C>) -> std::result::Result<(), Refusal>,
) -> Settled<(P, Statement<C>)> {
    match read(sent) {
        Settled::Answered((tag, statement)) => match accept(&tag, &statement) {
            Ok(()) => Settled::Answered((tag, statement)),
            Err(Refusal(why)) => {
                trace::<C>(handle, "refused");
                Settled::Unanswered(Why::Refused(why))
            }
        },
        unanswered => unanswered,
    }
}

pub(super) struct AloneOutcome<P, S> {
    sent: Option<Sent>,
    settled: Settled<(P, S)>,
}

pub(super) struct AloneSettle<'a, R, D, A> {
    pub handle: &'a str,
    pub read: R,
    pub diagnose: D,
    pub accept: A,
}

impl<C, P, R, D, A> Settle<C> for AloneSettle<'_, R, D, A>
where
    C: Answered,
    R: Fn(&Sent) -> Settled<(P, Statement<C>)>,
    D: Fn(&Sent) -> Vec<FieldError>,
    A: Fn(&P, &Statement<C>) -> std::result::Result<(), Refusal>,
{
    type Outcome = AloneOutcome<P, Statement<C>>;

    const TRACE_UNANSWERED: bool = true;

    fn settle(&mut self, sent: Sent) -> Self::Outcome {
        let settled = settle::<C, P>(&sent, self.handle, &self.read, &self.accept);
        AloneOutcome {
            sent: Some(sent),
            settled,
        }
    }

    fn cut_off(&mut self, sent: Sent) -> Self::Outcome {
        AloneOutcome {
            sent: Some(sent),
            settled: Settled::Unanswered(Why::CutOff),
        }
    }

    fn no_room(&mut self) -> Self::Outcome {
        AloneOutcome {
            sent: None,
            settled: Settled::Unanswered(Why::NoRoom),
        }
    }

    fn cut_off_sent<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Sent> {
        matches!(outcome.settled, Settled::Unanswered(Why::CutOff))
            .then_some(outcome.sent.as_ref())
            .flatten()
    }

    fn correction_due<'a>(&self, outcome: &'a Self::Outcome) -> Option<(&'a Sent, Correction)> {
        let sent = outcome.sent.as_ref()?;
        match &outcome.settled {
            Settled::Unanswered(why) => told(why, self.handle).map(|c| (sent, c)),
            Settled::Answered(_) => None,
        }
    }

    fn diagnose(&self, sent: &Sent) -> Vec<FieldError> {
        (self.diagnose)(sent)
    }

    fn unanswered<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Why> {
        match &outcome.settled {
            Settled::Unanswered(why) => Some(why),
            Settled::Answered(_) => None,
        }
    }
}

/// One subject or one item alone: send, one larger send after a cut-off,
/// one correction (unless `round.corrected`), then settle by [`Answered::ALONE`].
/// A request the backend refuses for its size is unanswered for want of room.
pub(super) async fn alone<C: Answered, P, R, D, A>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    round: RoundRequest,
    mut settlement: AloneSettle<'_, R, D, A>,
) -> Result<Settled<(P, Statement<C>)>>
where
    R: Fn(&Sent) -> Settled<(P, Statement<C>)>,
    D: Fn(&Sent) -> Vec<FieldError>,
    A: Fn(&P, &Statement<C>) -> std::result::Result<(), Refusal>,
{
    let outcome = run_round::<C, _>(llm, transport, round, &mut settlement).await?;
    if let Settled::Unanswered(why) = &outcome.settled {
        if C::ALONE == Alone::Fails {
            return Err(failed(why));
        }
    }
    Ok(outcome.settled)
}

/// What a reply said about the item `reference` names.
fn lone<K: Kind, S>(reference: &K::Ref, rows: Rows<K, S>) -> Settled<(Picked<K>, S)> {
    match rows
        .into_iter()
        .find(|(picked, _)| picked.reference == *reference)
    {
        Some((picked, Settled::Answered(statement))) => Settled::Answered((picked, statement)),
        Some((_, Settled::Unanswered(why))) => Settled::Unanswered(why),
        None => Settled::Unanswered(Why::Missing),
    }
}

/// `at`, an item of an `ask_each` and its place in the items, asked alone
/// about `input`. A request that does not show the item is not sent. After a
/// refusal, the request restates why and the item gets no further correction.
pub(super) async fn ask_alone<C>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    scope: &mut Scope,
    input: C::Input,
    call: &CallOptions,
    at: (usize, &<C::Answer as PerItem>::Item),
    refusal: Option<String>,
) -> Result<Settled<Entry<C>>>
where
    C: Answered,
    C::Answer: PerItem,
{
    let (index, item) = at;
    let input = match fitted::<C>(llm, scope, &input, call).await? {
        Fit::Unpacked => input,
        Fit::Cut(cut) => cut,
        Fit::Short(short) => return Err(short.refusal(llm)),
    };
    let contract = ContractCall::of::<C>(&input)?;
    let tagging = tagged(llm, &contract);
    let llm: &dyn LLMPort = &tagging;
    let (showing, request, validation_schema) = render_validated::<C>(llm, scope, &input, call)?;
    let Some(handle) = handle_of(&showing, item) else {
        trace::<C>(&index.to_string(), reason(&Why::NoRoom));
        if C::ALONE == Alone::Fails {
            return Err(failed(&Why::NoRoom));
        }
        return Ok(Settled::Unanswered(Why::NoRoom));
    };
    let corrected = refusal.is_some();
    let request = match refusal.and_then(|why| told(&Why::Refused(why), &handle)) {
        Some(correction) => request.restated(&correction.told),
        None => request,
    };
    let reference = item.reference();
    let read = |sent: &Sent| {
        lone(
            &reference,
            <C::Answer as PerItem>::read(&written(sent), &showing),
        )
    };
    let diagnose = |sent: &Sent| <C::Answer as PerItem>::diagnose(&written(sent), &showing);
    let accept = |picked: &Picked<<C::Answer as PerItem>::Item>, statement: &Statement<C>| {
        ruling::rule_for::<C>(&input, &showing, picked, statement)
    };
    alone::<C, _, _, _, _>(
        llm,
        transport,
        RoundRequest {
            request,
            validation_schema,
            handle: handle.clone(),
            corrected,
        },
        AloneSettle {
            handle: &handle,
            read,
            diagnose,
            accept,
        },
    )
    .await
}
