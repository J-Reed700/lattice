//! `find_image`'s pick: when the turn's model can see, the stored candidates
//! are shown to it in a side request and only those that clearly show the
//! subject are kept. A side request rather than the transcript, because
//! llama.cpp takes pictures in user messages only and one placed in the
//! conversation would sit in its prefix for the rest of the turn. The pick
//! never fails the tool: on any error every candidate is kept.
//! Design: docs/design/2026-10-17-chat-vision.md §9.

use std::collections::HashSet;
use std::time::Instant;

use lattice_core::application::contracts::images::{ChatImageDto, FoundImage};
use lattice_core::application::ports::llm_port::{ImagePart, InferencePriority, SamplingOverride};
use lattice_core::application::services::grounded_generation::CallOptions;
use lattice_core::application::services::model_contract::ask::{
    ask_once, failed, Alone, Answered, Plain, Says, Settled,
};
use lattice_core::application::services::model_contract::shape::PickSome;
use lattice_core::application::services::model_contract::shown::{
    Drawn, Kind, Scope, Showing, Told,
};
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::domain::models::vision::VisionGeometry;
use lattice_core::shared::error::Result;
use serde::{Deserialize, Serialize};
use tracing::info;

use super::calls::{run_tool_bounded, CallScope, ToolRun};

/// The same text on every pick, so a server can keep it cached.
pub(super) const PICK_SYSTEM: &str = "You judge candidate pictures for a reader. Keep a \
candidate only if it clearly shows the subject asked for. Keep none when none does.";

/// Asks which of the pictures shown clearly show a subject.
struct ImagePick;

impl Contract for ImagePick {
    const ID: ContractId = ContractId::new("image-pick");
    type Input = Input;
}

/// A picture the model is shown, with the caption it was found under.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Candidate {
    /// The ref the answer writes, e.g. `img-1`.
    image_ref: String,
    caption: Told<String>,
    picture: ImagePart,
}

impl Kind for Candidate {
    const PREFIX: &'static str = "p";
    const DRAWN: Drawn = Drawn::Itself;
    type Ref = String;

    fn reference(&self) -> String {
        self.image_ref.clone()
    }
}

/// What the pictures are judged against, and the pictures.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Input {
    subject: Told<String>,
    question: Told<String>,
    candidates: Vec<Candidate>,
}

impl Answered for ImagePick {
    type Answer = PickSome<Candidate>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        let shown = showing.show(&input.candidates)?;
        let listed: Vec<String> = shown
            .iter()
            .map(|(handle, candidate)| format!("{} {:?}", handle.bracketed(), candidate.caption.0))
            .collect();
        let task = format!(
            "Subject: {}\nContext: {}\nCandidates, in the order of the pictures: {}\n\
             Answer with `picks`, the list of the candidates to keep. Leave it empty to keep none.",
            input.subject.0,
            input.question.0,
            listed.join(", ")
        );
        Ok(Says {
            images: input
                .candidates
                .iter()
                .map(|candidate| candidate.picture.clone())
                .collect(),
            ..Says::new(PICK_SYSTEM, task)
        })
    }
}

/// The verdict on one `find_image` call's candidates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Picked {
    /// Refs to keep: the ones judged to show the subject, and any candidate
    /// that could not be shown to the model, which is kept unjudged.
    pub(super) kept: HashSet<String>,
    /// How many candidates the model was shown.
    pub(super) shown: usize,
}

/// Ask the turn's model which candidates show `query`. `None` when the pick
/// did not reach a verdict; the reason is logged and the caller keeps every
/// candidate.
pub(super) async fn pick(
    scope: &CallScope<'_>,
    geometry: VisionGeometry,
    query: &str,
    candidates: &[FoundImage],
    stored: &[ChatImageDto],
) -> Option<Picked> {
    let started = Instant::now();
    let images = scope.container.chat_images();
    // The whole pick costs about one picture in the answer, and no candidate
    // less than the geometry's smallest rendering.
    let count = u32::try_from(stored.len().max(1)).unwrap_or(u32::MAX);
    let per = geometry.min_tokens().max(geometry.max_tokens() / count);
    let mut shown = Vec::new();
    let mut unjudged = HashSet::new();
    for picture in stored {
        let Some(candidate) = candidates.iter().find(|found| found.r#ref == picture.r#ref) else {
            continue;
        };
        match images.prepared(&picture.id, geometry, Some(per)).await {
            Ok(Some(prepared)) => shown.push(Candidate {
                image_ref: candidate.r#ref.clone(),
                caption: Told(candidate.caption.clone()),
                picture: prepared.into_part(candidate.r#ref.clone()),
            }),
            outcome => {
                if let Err(error) = outcome {
                    info!(%error, image_ref = picture.r#ref.as_str(), "A find_image candidate could not be prepared for the pick");
                }
                unjudged.insert(candidate.r#ref.clone());
            }
        }
    }
    if shown.is_empty() {
        skipped("no candidate could be prepared");
        return None;
    }
    let judged = shown.len();
    let tokens: usize = shown.iter().map(|one| one.picture.tokens as usize).sum();
    let input = Input {
        subject: Told(query.trim().to_owned()),
        question: Told(scope.question.trim().to_owned()),
        candidates: shown,
    };
    let mut kept = chosen(scope, &input).await?;
    kept.extend(unjudged);
    info!(
        candidates = judged,
        kept = kept.len(),
        tokens,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "chat.image_pick"
    );
    Some(Picked {
        kept,
        shown: judged,
    })
}

/// The refs of the candidates the model keeps, or `None` when it gave no
/// verdict in the time the turn has left.
async fn chosen(scope: &CallScope<'_>, input: &Input) -> Option<HashSet<String>> {
    let Ok(remaining) = scope.clock.remaining() else {
        skipped("the turn is out of time");
        return None;
    };
    let call = CallOptions {
        sampling: Some(SamplingOverride::deterministic()),
        // Part of the turn the reader is waiting on: Stop cancels it, and
        // the turn's clock bounds it rather than a timeout of its own.
        priority: InferencePriority::Interactive,
        cancel: Some(scope.cancel.clone()),
        no_time_limit: true,
        cache_key: Some(format!("{}:image-pick", scope.conv_id)),
        ..Default::default()
    };
    let mut names = Scope::for_question();
    let settled = match run_tool_bounded(
        ask_once::<ImagePick>(scope.llm.as_ref(), &Plain, &mut names, input, &call),
        remaining,
        scope.cancel.cancelled(),
    )
    .await
    {
        ToolRun::Finished(Ok(settled)) => settled,
        ToolRun::Finished(Err(error)) => {
            skipped(&error.to_string());
            return None;
        }
        ToolRun::TimedOut => {
            skipped("the turn ran out of time");
            return None;
        }
        ToolRun::Cancelled => {
            skipped("the turn was stopped");
            return None;
        }
    };
    match settled {
        Settled::Answered(picks) => Some(picks.into_iter().map(|pick| pick.reference).collect()),
        Settled::Unanswered(why) => {
            skipped(&failed(&why).to_string());
            None
        }
    }
}

fn skipped(reason: &str) {
    info!(reason, "chat.image_pick_skipped");
}

#[cfg(test)]
mod tests;
