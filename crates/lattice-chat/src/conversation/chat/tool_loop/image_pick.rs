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
    self, Alone, Answered, Plain, Says, Settled,
};
use lattice_core::application::services::model_contract::shape::{
    Authored, Ended, Fields, Form, RawJson, Schema, Single, Value as ShapeValue, Written,
};
use lattice_core::application::services::model_contract::shown::{Scope, Showing, Told};
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::domain::models::vision::VisionGeometry;
use lattice_core::shared::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::info;

use super::calls::{run_tool_bounded, CallScope, ToolRun};

/// The same text on every pick, so a server can keep it cached.
pub(super) const PICK_SYSTEM: &str = "You judge candidate pictures for a reader. Keep a \
candidate only if it clearly shows the subject asked for. Keep none when none does.";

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
    let mut parts = Vec::new();
    let mut judged: Vec<&FoundImage> = Vec::new();
    let mut unjudged = HashSet::new();
    for picture in stored {
        let Some(candidate) = candidates.iter().find(|found| found.r#ref == picture.r#ref) else {
            continue;
        };
        match images.prepared(&picture.id, geometry, Some(per)).await {
            Ok(Some(prepared)) => {
                parts.push(prepared.into_part(candidate.r#ref.clone()));
                judged.push(candidate);
            }
            outcome => {
                if let Err(error) = outcome {
                    info!(%error, image_ref = picture.r#ref.as_str(), "A find_image candidate could not be prepared for the pick");
                }
                unjudged.insert(candidate.r#ref.clone());
            }
        }
    }
    if judged.is_empty() {
        skipped("no candidate could be prepared");
        return None;
    }
    let tokens: usize = parts.iter().map(|part| part.tokens as usize).sum();
    let candidates_input: Vec<CandidateImage> = judged
        .iter()
        .zip(parts)
        .map(|(found, part)| CandidateImage {
            r#ref: found.r#ref.clone(),
            caption: Told(found.caption.clone()),
            part: Some(part),
        })
        .collect();
    let input = ImagePickInput {
        query: Told(query.trim().to_owned()),
        question: Told(scope.question.trim().to_owned()),
        candidates: candidates_input,
    };
    let call = CallOptions {
        sampling: Some(SamplingOverride::deterministic()),
        // Part of the turn the reader is waiting on: Stop cancels it, and
        // the turn's clock bounds it rather than a timeout of its own.
        priority: InferencePriority::Interactive,
        cancel: Some(scope.cancel.clone()),
        no_time_limit: true,
        cache_key: Some(format!("{}:image-pick", scope.conv_id)),
        ..CallOptions::default()
    };

    let remaining = match scope.clock.remaining() {
        Ok(remaining) => remaining,
        Err(_) => {
            skipped("the turn is out of time");
            return None;
        }
    };
    let mut scope_ids = Scope::for_question();
    let settled = match run_tool_bounded(
        ask::ask_once::<ImagePick>(scope.llm.as_ref(), &Plain, &mut scope_ids, &input, &call),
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
    let Settled::Answered(raw) = settled else {
        skipped("the verdict could not be read");
        return None;
    };
    let Some(chosen) = parse_keep(&raw) else {
        skipped("the verdict could not be read");
        return None;
    };
    let mut kept: HashSet<String> = judged
        .iter()
        .filter(|candidate| chosen.contains(&candidate.r#ref))
        .map(|candidate| candidate.r#ref.clone())
        .collect();
    kept.extend(unjudged);
    info!(
        candidates = judged.len(),
        kept = kept.len(),
        tokens,
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "chat.image_pick"
    );
    Some(Picked {
        kept,
        shown: judged.len(),
    })
}

fn skipped(reason: &str) {
    info!(reason, "chat.image_pick_skipped");
}

struct ImagePick;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CandidateImage {
    r#ref: String,
    caption: Told<String>,
    #[serde(skip)]
    part: Option<ImagePart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ImagePickInput {
    query: Told<String>,
    question: Told<String>,
    candidates: Vec<CandidateImage>,
}

#[derive(Debug, Clone)]
struct ImageKeep {
    keep: Vec<String>,
}

impl Authored for ImageKeep {
    fn form() -> Form {
        Form::new().texts("keep")
    }

    fn read(fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self {
            keep: fields.texts("keep")?,
        })
    }
}

impl Contract for ImagePick {
    const ID: ContractId = ContractId::new("chat-image-pick");
    type Input = ImagePickInput;
}

impl Answered for ImagePick {
    type Answer = RawJson;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &ImagePickInput, _showing: &mut Showing<'_>) -> Result<Says> {
        let mut listed = Vec::with_capacity(input.candidates.len());
        let mut images = Vec::with_capacity(input.candidates.len());
        for candidate in &input.candidates {
            listed.push(format!("{} {:?}", candidate.r#ref, candidate.caption.0));
            if let Some(mut part) = candidate.part.clone() {
                part.alt = candidate.r#ref.clone();
                images.push(part);
            }
        }
        let user = format!(
            "Subject: {}\nContext: {}\nCandidates in order: {}\nReturn JSON.",
            input.query.0,
            input.question.0,
            listed.join(", ")
        );
        let mut says = Says::new(PICK_SYSTEM, user);
        says.images = images;
        Ok(says)
    }

    fn dynamic_schema(input: &ImagePickInput) -> Option<Schema> {
        let refs: Vec<serde_json::Value> = input
            .candidates
            .iter()
            .map(|candidate| json!(candidate.r#ref))
            .collect();
        Some(Schema::from_json(json!({
            "type": "object",
            "properties": {
                "keep": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": refs
                    }
                }
            },
            "required": ["keep"],
            "additionalProperties": false
        })))
    }
}

fn parse_keep(raw: &str) -> Option<HashSet<String>> {
    let mut scope = Scope::for_question();
    let showing = scope.request();
    let written = Written {
        text: raw,
        ended: Ended::Complete,
        first_token_logprobs: None,
    };
    match ShapeValue::<ImageKeep>::read(&written, &showing) {
        Settled::Answered(verdict) => Some(verdict.keep.into_iter().collect()),
        Settled::Unanswered(_) => None,
    }
}

#[cfg(test)]
mod tests;
