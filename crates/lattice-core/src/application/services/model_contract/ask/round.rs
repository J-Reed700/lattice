//! The single round driver for model-contract asks: send, cut-off larger
//! retry, correction follow-up, and send-error classification.

use super::super::request::GroundedRequest;
use super::super::shape::{FieldError, Why};
use super::diagnostics::{reason, trace, Correction};
use super::fitting::{correction_for, larger_if_room};
use super::schema_validation::CompiledSchema;
use super::{Alone, Answered, Sent, Transport, Usage};
use crate::application::ports::llm_port::{Finish, LLMPort};
use crate::shared::error::{AppError, ErrorClass, Result};

/// Inputs for one send / larger / correct / settle round.
pub(super) struct RoundRequest {
    pub request: GroundedRequest,
    pub validation_schema: Option<CompiledSchema>,
    pub handle: String,
    pub corrected: bool,
}

/// How a round settles replies and decides follow-ups.
pub(super) trait Settle<C: Answered> {
    type Outcome;

    const TRACE_UNANSWERED: bool;

    fn settle(&mut self, sent: Sent) -> Self::Outcome;
    fn cut_off(&mut self, sent: Sent) -> Self::Outcome;
    fn no_room(&mut self) -> Self::Outcome;
    fn cut_off_sent<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Sent>;
    fn correction_due<'a>(&self, outcome: &'a Self::Outcome) -> Option<(&'a Sent, Correction)>;
    fn diagnose(&self, sent: &Sent) -> Vec<FieldError>;
    fn unanswered<'a>(&self, outcome: &'a Self::Outcome) -> Option<&'a Why>;
}

fn make_cut_off_sent(request: GroundedRequest) -> Sent {
    Sent {
        request,
        text: String::new(),
        finish: Finish::CutOff,
        usage: Usage::default(),
        first_token_logprobs: None,
    }
}

/// A send that failed: an unusable or oversized request releases kept work
/// via `transport.unanswered`; one the backend refuses for its size leaves a
/// pending ask unanswered for want of room, and every other error stands.
async fn failed_send<C: Answered, S: Settle<C>>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    asked: &GroundedRequest,
    error: AppError,
    settle: &mut S,
) -> Result<S::Outcome> {
    let class = ErrorClass::of(&error);
    if C::ALONE == Alone::Pending && class == ErrorClass::DoesNotFit {
        return Ok(settle.no_room());
    }
    if matches!(class, ErrorClass::Unusable | ErrorClass::DoesNotFit) {
        transport.unanswered(llm, asked).await?;
    }
    Err(error)
}

/// Executes one round: initial send, optional larger send after cut-off,
/// optional correction follow-up, and `unanswered` release.
pub(super) async fn run_round<C: Answered, S: Settle<C>>(
    llm: &dyn LLMPort,
    transport: &impl Transport,
    round: RoundRequest,
    settle: &mut S,
) -> Result<S::Outcome> {
    let asked = round.request.clone();
    let mut outcome = match transport.send(llm, round.request).await {
        Ok(sent) => settle.settle(sent),
        Err(AppError::AnswerCutOff(_)) => settle.cut_off(make_cut_off_sent(asked.clone())),
        Err(error) => return failed_send(llm, transport, &asked, error, settle).await,
    };

    if let Some(sent) = settle.cut_off_sent(&outcome) {
        if let Some(larger) = larger_if_room(llm, sent).await {
            let larger_asked = larger.request().clone();
            outcome = match transport.follow(llm, larger).await {
                Ok(reply) => settle.settle(reply),
                Err(AppError::AnswerCutOff(_)) => settle.cut_off(make_cut_off_sent(larger_asked)),
                Err(error) => return failed_send(llm, transport, &asked, error, settle).await,
            };
        }
    }

    if !round.corrected {
        if let Some((sent, correction)) = settle.correction_due(&outcome) {
            let field_errors = settle.diagnose(sent);
            if let Some(again) = correction_for(
                llm,
                sent,
                &correction,
                round.validation_schema.as_ref(),
                &field_errors,
            )
            .await
            {
                let again_asked = again.request().clone();
                outcome = match transport.follow(llm, again).await {
                    Ok(reply) => settle.settle(reply),
                    Err(AppError::AnswerCutOff(_)) => {
                        settle.cut_off(make_cut_off_sent(again_asked))
                    }
                    Err(error) => return failed_send(llm, transport, &asked, error, settle).await,
                };
            }
        }
    }

    if let Some(why) = settle.unanswered(&outcome) {
        transport.unanswered(llm, &asked).await?;
        if S::TRACE_UNANSWERED && !matches!(why, Why::Refused(_)) {
            trace::<C>(&round.handle, reason(why));
        }
    }
    Ok(outcome)
}
