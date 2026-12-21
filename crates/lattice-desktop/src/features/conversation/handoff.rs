//! Carrying a conversation on in a new one.
//!
//! A long thread gets slow and its early turns fall out of the model's window.
//! This summarizes it into a handoff note and opens a fresh conversation in the
//! same space whose first message is that note, so the next question starts
//! from what the old thread established rather than from nothing.
use super::branching_dto::{
    ContinueInNewConversationRequestDto, ContinueInNewConversationResponseDto,
};
use crate::features::conversation::chat::ports::ChatRuntime;
use lattice_core::application::ports::conversation_memory::ConversationMemoryPort;
use lattice_core::application::ports::llm_port::{
    chars_within_tokens, InferencePriority, ModelRequirements,
};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::grounded_generation::{
    self, CallOptions, EvidencePassage, EvidenceSelection, GroundedRequest,
};
use lattice_core::application::services::model_contract::legacy;
use lattice_core::domain::conversation::memory::{SuppressedSpan, SuppressionsByMessage};
use lattice_core::domain::conversation::{
    ConversationMessage, ConversationMessageStatus, MessageRole,
};
use lattice_core::shared::{error::AppError, ipc::ApiError};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// The transcript as evidence, one passage per message under its id. Failed
/// and empty turns are left out: they are not part of what the conversation
/// established.
fn transcript_passages(messages: &[ConversationMessage]) -> Vec<EvidencePassage> {
    messages
        .iter()
        .filter(|message| {
            !message.content.trim().is_empty()
                && message.status != ConversationMessageStatus::FAILED
        })
        .map(|message| EvidencePassage {
            id: message.id.clone(),
            label: format!("{}:", message.role.to_string().to_uppercase()),
            // A picture reaches the summary as its caption, and a question's
            // attached pictures as caption lines.
            text: replayed_text(message),
            rank: 1.0,
        })
        .collect()
}

/// A message as the summary model reads it: pictures as captions.
fn replayed_text(message: &ConversationMessage) -> String {
    let text = lattice_core::shared::markdown_media::images_to_captions(
        &message.text_without_references(),
    );
    let pictures = if message.role == MessageRole::User {
        lattice_core::shared::markdown_media::attached_picture_names(message.metadata.as_deref())
    } else {
        Vec::new()
    };
    lattice_core::shared::markdown_media::with_picture_captions(text.trim(), &pictures)
}

/// The transcript in parts that each fit `room` tokens, in order, at message
/// boundaries. A message longer than a whole part is carried across several,
/// every piece labelled, so nothing the conversation said is cut.
fn transcript_parts(
    llm: &dyn LLMPort,
    passages: Vec<EvidencePassage>,
    room: usize,
) -> Vec<Vec<EvidencePassage>> {
    let piece_chars = chars_within_tokens(room, llm.chars_per_token()).max(1);
    let mut parts: Vec<Vec<EvidencePassage>> = Vec::new();
    let mut current: Vec<EvidencePassage> = Vec::new();
    let mut used = 0usize;
    for passage in passages {
        for piece in split_passage(passage, piece_chars) {
            let cost = grounded_generation::passage_tokens(llm, &piece);
            if !current.is_empty() && used + cost > room {
                parts.push(std::mem::take(&mut current));
                used = 0;
            }
            used += cost;
            current.push(piece);
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// One passage as pieces of at most `max_chars`, cut at whitespace where one
/// is near; the second and later pieces say they continue the message.
fn split_passage(passage: EvidencePassage, max_chars: usize) -> Vec<EvidencePassage> {
    if passage.text.chars().count() <= max_chars {
        return vec![passage];
    }
    let mut pieces = Vec::new();
    let mut rest = passage.text.as_str();
    while !rest.is_empty() {
        let end = rest
            .char_indices()
            .nth(max_chars)
            .map_or(rest.len(), |(index, _)| index);
        let cut = if end == rest.len() {
            end
        } else {
            rest.get(..end)
                .and_then(|head| head.rfind(char::is_whitespace))
                .filter(|space| *space > end / 2)
                .unwrap_or(end)
        };
        let (head, tail) = rest.split_at(cut);
        rest = tail.trim_start();
        let head = head.trim();
        if head.is_empty() {
            continue;
        }
        let label = if pieces.is_empty() {
            passage.label.clone()
        } else {
            format!("{} (continued)", passage.label.trim_end_matches(':'))
        };
        pieces.push(EvidencePassage {
            id: format!("{}#{}", passage.id, pieces.len()),
            label,
            text: head.to_string(),
            rank: passage.rank,
        });
    }
    pieces
}

/// A summarizing call's words: what the material is, said before it, and what
/// to write from it, said after it, so the model reads its job last rather
/// than the conversation's last message.
struct Prompt {
    task: String,
    closing: String,
}

fn notes_task(title: &str, index: usize, total: usize) -> Prompt {
    Prompt {
        task: format!("Below is part {index} of {total} of the conversation \"{title}\"."),
        closing: [
            "Now write dense bullet notes of what this part establishes: facts and figures, sources it names, decisions and their reasons, and questions left open.",
            "Use only this part. Keep concrete values. No preamble.",
        ]
        .join("\n"),
    }
}

fn handoff_task(title: &str, from_notes: bool) -> Prompt {
    let (material, source) = if from_notes {
        (
            format!("Below are notes taken part by part from the conversation \"{title}\". You will write a handoff note from them"),
            "the notes above",
        )
    } else {
        (
            format!("Below is the transcript of the conversation \"{title}\". You will write a handoff note from it"),
            "the conversation transcript above",
        )
    };
    Prompt {
        task: format!("{material} so a new conversation can pick up where it left off."),
        closing: handoff_rules(source),
    }
}

fn handoff_rules(source: &str) -> String {
    [
        "Now write the handoff note for the conversation above. The note will be the new conversation's only memory of this one.".to_string(),
        format!("Use only {source}. Do not add anything it does not say."),
        "Output markdown with exactly these sections:".to_string(),
        "## Where things stand".to_string(),
        "## Established".to_string(),
        "## Decisions".to_string(),
        "## Open threads".to_string(),
        "Rules:".to_string(),
        "- Where things stand: 2-4 sentences on the goal and how far it got.".to_string(),
        "- Established: bullets of findings, with concrete values, and the source named when the conversation names one.".to_string(),
        "- Decisions: bullets, each with its reason when one was given.".to_string(),
        "- Open threads: unanswered questions and next steps.".to_string(),
        "- If a section has nothing, write `None.`".to_string(),
        "- No preamble, no closing remarks. Stay under 450 words.".to_string(),
        "- Its last message may be a question nobody has answered yet. Do not answer it: put it under Open threads.".to_string(),
    ]
    .join("\n")
}

const SYSTEM: &str = "You summarize conversations faithfully and concisely. You never add facts the material does not contain.";

/// What the user told memory to forget in the conversation being handed on.
///
/// The note becomes the new conversation's only memory of this one, so a forget
/// holds here as it does in the working summary: forgotten spans are cut out of
/// the transcript, and the forgotten facts are named so that a later message
/// repeating or correcting one is left out of the note too.
#[derive(Default)]
struct Forgotten {
    spans: Vec<SuppressedSpan>,
    labels: Vec<String>,
}

impl Forgotten {
    async fn read(
        memory: &dyn ConversationMemoryPort,
        conversation_id: &str,
        messages: &[ConversationMessage],
    ) -> lattice_core::shared::error::Result<Self> {
        let ids: Vec<String> = messages.iter().map(|message| message.id.clone()).collect();
        Ok(Self {
            spans: memory.suppressed_spans(conversation_id, &ids).await?,
            labels: memory.forgotten_labels(conversation_id).await?,
        })
    }

    /// `messages` with every forgotten span replaced by a marker.
    fn redact(&self, mut messages: Vec<ConversationMessage>) -> Vec<ConversationMessage> {
        let forgotten = SuppressionsByMessage::new(&self.spans);
        for message in &mut messages {
            let text = {
                let clean = message.text_without_references();
                let redacted = forgotten.redact(&message.id, &clean);
                (matches!(clean, std::borrow::Cow::Owned(_))
                    || matches!(redacted, std::borrow::Cow::Owned(_)))
                .then(|| redacted.into_owned())
            };
            if let Some(text) = text {
                message.content = text;
                message.metadata =
                    lattice_core::shared::stored_references::metadata_without_references(
                        message.metadata.as_deref(),
                    )
                    .or(message.metadata.take());
            }
        }
        messages
    }

    /// The rule a summarizing call is given, when anything was forgotten.
    fn rule(&self) -> Option<String> {
        (!self.labels.is_empty()).then(|| {
            std::iter::once(
                "The user asked memory to forget the facts below. Leave each of them out, with any value, name or number it gives, even where the material repeats or corrects it. [forgotten] marks text already removed: do not guess what it was.".to_string(),
            )
            .chain(self.labels.iter().map(|label| format!("- {label}")))
            .collect::<Vec<_>>()
            .join("\n")
        })
    }
}
/// One call's wall-clock limit. A long part on a local model takes a few
/// minutes; past this something is stuck.
const CALL_TIME_BUDGET: Duration = Duration::from_secs(10 * 60);
const CALL_MAX_OUTPUT_TOKENS: usize = 2_048;

/// One summarizing call that carries every passage it is given whole, told
/// what was forgotten. Every call and every room estimate is built here, so the
/// rule is counted wherever the transcript is planned.
fn summary_request(
    prompt: Prompt,
    forgotten: &Forgotten,
    evidence: Vec<EvidencePassage>,
    conversation_id: &str,
) -> GroundedRequest {
    let mut request = legacy::grounded(SYSTEM, prompt.task);
    let says = legacy::grounded_says(&mut request);
    *says.closing = match forgotten.rule() {
        Some(rule) => format!("{}\n\n{rule}", prompt.closing),
        None => prompt.closing,
    };
    *says.evidence = evidence;
    *says.selection = EvidenceSelection::All;
    *says.output_tokens = CALL_MAX_OUTPUT_TOKENS;
    request.call = CallOptions {
        // Namespace the slot key so handoff summarization never evicts the
        // live conversation's `id_slot` KV cache on llama-server while still
        // sharing a dedicated slot across multi-part handoff chunks.
        priority: InferencePriority::Interactive,
        cancel: None,
        cache_key: Some(format!("{conversation_id}:handoff")),
        // A summary needs no hidden chain of thought, and a reasoning model
        // left to it can spend the whole budget before writing a word. Keep
        // the configured non-thinking sampling profile rather than greedy
        // decoding so long summaries do not loop on Qwen3.5/3.6.
        reasoning_effort: Some("none".into()),
        time_budget: Some(CALL_TIME_BUDGET),
        ..Default::default()
    };
    request
}

async fn ask_model(llm: &dyn LLMPort, request: GroundedRequest) -> Result<String, ApiError> {
    let output = grounded_generation::generate(llm, request)
        .await
        .map_err(|error| ApiError::from(AppError::from(error)))?;
    tracing::debug!(
        input_tokens = output.accounting.total_input,
        input_budget = output.accounting.input_budget,
        "Continue in new chat: request planned"
    );
    if output.finish() == lattice_core::application::ports::llm_port::Finish::CutOff {
        return Err(ApiError::from(AppError::AnswerCutOff(
            "The conversation summary was cut off before it finished.".to_string(),
        )));
    }
    let text = output.text.trim();
    if text.is_empty() {
        return Err(ApiError::from(AppError::Other(
            "The model returned an empty summary.".to_string(),
        )));
    }
    Ok(text.to_string())
}

/// The conversations being summarized right now. Owned by the conversation
/// DI, so every handoff in the process claims from one set.
#[derive(Default)]
pub struct HandoffsInFlight(std::sync::Mutex<HashSet<String>>);

/// A claimed conversation. The guard releases its id on drop, so an error or
/// a panic cannot leave a conversation locked.
struct HandoffClaim {
    set: Arc<HandoffsInFlight>,
    id: String,
}

impl HandoffsInFlight {
    /// Claim a conversation for summarizing, or `None` when one is already
    /// running. The returned guard releases the claim on drop.
    fn claim(set: &Arc<HandoffsInFlight>, id: &str) -> Option<HandoffClaim> {
        let mut running = set
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        running.insert(id.to_string()).then(|| HandoffClaim {
            set: Arc::clone(set),
            id: id.to_string(),
        })
    }
}

impl Drop for HandoffClaim {
    fn drop(&mut self) {
        self.set
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.id);
    }
}

pub async fn continue_in_new_conversation_impl(
    request: ContinueInNewConversationRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<ContinueInNewConversationResponseDto, ApiError> {
    let source_id = request.conversation_id.trim().to_string();
    let branches = runtime.conversation_branches();
    let aggregate = runtime
        .conversation_service()
        .get_conversation(&source_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::from(AppError::NotFound(format!(
                "Conversation {} not found",
                source_id
            )))
        })?;
    let source_title = aggregate.title().to_string();
    let messages = aggregate.messages().to_vec();
    let forgotten = Forgotten::read(
        runtime.conversation_memory().as_ref(),
        &source_id,
        &messages,
    )
    .await
    .map_err(ApiError::from)?;
    let messages = forgotten.redact(messages);
    let passages = transcript_passages(&messages);
    if passages.is_empty() {
        return Err(ApiError::from(AppError::InvalidInput(
            "This conversation has nothing to summarize yet.".to_string(),
        )));
    }

    // One summary per conversation at a time. A second click, or a click after
    // a page reload lost the first one's spinner, would otherwise start a
    // parallel run and open a second copy.
    let _running = match HandoffsInFlight::claim(&runtime.handoffs_in_flight(), &source_id) {
        Some(guard) => guard,
        None => {
            return Err(ApiError::from(AppError::InvalidState(
                "This conversation is already being summarized.".to_string(),
            )))
        }
    };

    // Straight to the model, as compaction does: no conversation, retrieval,
    // tools or streaming. The summary is written by the source chat's own model,
    // pinned until the handoff is done.
    let pin = runtime
        .chat_llm_for(&source_id, None, ModelRequirements::default())
        .await
        .map_err(ApiError::from)?;
    let llm = std::sync::Arc::clone(&pin.llm);
    // The whole transcript in one call when the window holds it; otherwise it
    // is noted part by part, each part as much as the window holds, and the
    // notes are merged.
    let whole_room = grounded_generation::evidence_room(
        llm.as_ref(),
        &summary_request(
            handoff_task(&source_title, false),
            &forgotten,
            Vec::new(),
            &source_id,
        ),
    )
    .map_err(|error| ApiError::from(AppError::from(error)))?;
    let transcript_tokens: usize = passages
        .iter()
        .map(|passage| grounded_generation::passage_tokens(llm.as_ref(), passage))
        .sum();
    let parts = if transcript_tokens <= whole_room {
        vec![passages]
    } else {
        let part_room = grounded_generation::evidence_room(
            llm.as_ref(),
            &summary_request(
                notes_task(&source_title, usize::MAX, usize::MAX),
                &forgotten,
                Vec::new(),
                &source_id,
            ),
        )
        .map_err(|error| ApiError::from(AppError::from(error)))?;
        transcript_parts(llm.as_ref(), passages, part_room)
    };
    tracing::info!(
        conversation_id = %source_id,
        parts = parts.len(),
        transcript_tokens,
        provider = llm.provider_name(),
        model = llm.model_name(),
        "Continue in new chat: summarizing"
    );
    let ask = |request: GroundedRequest, step: &'static str| {
        let llm = std::sync::Arc::clone(&llm);
        let source_id = source_id.clone();
        async move {
            let started = std::time::Instant::now();
            let result = ask_model(llm.as_ref(), request).await;
            match &result {
                Ok(text) => tracing::info!(
                    conversation_id = %source_id,
                    step,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    output_chars = text.len(),
                    "Continue in new chat: model call finished"
                ),
                Err(error) => tracing::warn!(
                    conversation_id = %source_id,
                    step,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = ?error,
                    "Continue in new chat: model call failed"
                ),
            }
            result
        }
    };

    let total = parts.len();
    let summary = if total == 1 {
        let transcript = parts.into_iter().flatten().collect();
        ask(
            summary_request(
                handoff_task(&source_title, false),
                &forgotten,
                transcript,
                &source_id,
            ),
            "handoff",
        )
        .await?
    } else {
        let mut notes = Vec::with_capacity(total);
        for (index, part) in parts.into_iter().enumerate() {
            notes.push(
                ask(
                    summary_request(
                        notes_task(&source_title, index + 1, total),
                        &forgotten,
                        part,
                        &source_id,
                    ),
                    "notes",
                )
                .await?,
            );
        }
        let material = EvidencePassage {
            id: "notes".to_string(),
            label: String::new(),
            text: notes.join("\n\n---\n\n"),
            rank: 1.0,
        };
        ask(
            summary_request(
                handoff_task(&source_title, true),
                &forgotten,
                vec![material],
                &source_id,
            ),
            "handoff",
        )
        .await?
    };

    let new_id = uuid::Uuid::new_v4().to_string();
    let new_title = format!("{} · continued", source_title);
    let metadata = serde_json::json!({
        "continuedFrom": { "conversationId": source_id, "title": source_title },
    })
    .to_string();

    branches
        .create_continuation(&source_id, &new_id, &new_title, &summary, &metadata)
        .await
        .map_err(ApiError::from)?;
    let created = branches
        .find_by_id(&new_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::from(AppError::InvalidState(
                "The new conversation was created but could not be read back.".to_string(),
            ))
        })?;

    Ok(ContinueInNewConversationResponseDto {
        conversation: branches
            .project_conversation(&created)
            .await
            .map_err(ApiError::from)?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use lattice_core::domain::conversation::memory::compute_digest;

    fn passage(id: &str, label: &str, text: &str) -> EvidencePassage {
        EvidencePassage {
            id: id.into(),
            label: label.into(),
            text: text.into(),
            rank: 1.0,
        }
    }

    #[test]
    fn a_message_longer_than_a_part_is_carried_across_parts_not_cut() {
        let llm = crate::features::llm::engine::factory::MockLLMPort::new();
        let long = "word ".repeat(2_000);
        let parts = transcript_parts(
            &llm,
            vec![
                passage("m1", "USER:", "short question"),
                passage("m2", "ASSISTANT:", &long),
            ],
            300,
        );

        assert!(parts.len() > 2, "{} parts", parts.len());
        let carried: String = parts
            .iter()
            .flatten()
            .filter(|piece| piece.id.starts_with("m2"))
            .map(|piece| piece.text.split_whitespace().count().to_string() + " ")
            .collect();
        let words: usize = carried
            .split_whitespace()
            .map(|n| n.parse::<usize>().unwrap())
            .sum();
        assert_eq!(words, 2_000, "every word of the long answer is carried");
        assert!(parts
            .iter()
            .flatten()
            .any(|piece| piece.label == "ASSISTANT (continued)"));
        for part in &parts {
            let cost: usize = part
                .iter()
                .map(|piece| grounded_generation::passage_tokens(&llm, piece))
                .sum();
            assert!(
                cost <= 300 || part.len() == 1,
                "a part overran its room: {cost}"
            );
        }
    }

    #[test]
    fn the_summary_reads_an_answer_without_its_references() {
        use lattice_core::domain::conversation::MessageRole;
        use lattice_core::shared::types::ConversationId;
        let content = "The pass is open [s1] in May.";
        let start = content.find("[s1]").unwrap();
        let message = |content: &str, metadata: Option<String>| ConversationMessage {
            id: "a1".into(),
            conversation_id: ConversationId::new(),
            role: MessageRole::Assistant,
            content: content.into(),
            tokens: 0,
            created_at: chrono::Utc::now(),
            metadata,
            status: "completed".into(),
        };
        let saved = serde_json::json!({"references": [{"start": start, "end": start + 4}]});
        let cleaned = transcript_passages(&[
            message(content, Some(saved.to_string())),
            message("Open in May [1].", None),
        ]);
        assert_eq!(cleaned[0].text, "The pass is open in May.");
        assert_eq!(cleaned[1].text, "Open in May [1].");

        let forgotten = Forgotten {
            spans: vec![SuppressedSpan {
                message_id: "a1".into(),
                start_byte: 12,
                end_byte: 16,
                content_digest: compute_digest("The pass is open in May."),
            }],
            labels: vec!["The pass is open".into()],
        };
        let redacted =
            transcript_passages(&forgotten.redact(vec![message(content, Some(saved.to_string()))]));
        assert_eq!(redacted[0].text, "The pass is [forgotten] in May.");
    }

    #[test]
    fn failed_and_empty_messages_are_not_evidence() {
        use lattice_core::domain::conversation::MessageRole;
        use lattice_core::shared::types::ConversationId;
        let message = |id: &str, content: &str, status: &str| ConversationMessage {
            id: id.into(),
            conversation_id: ConversationId::new(),
            role: MessageRole::User,
            content: content.into(),
            tokens: 0,
            created_at: chrono::Utc::now(),
            metadata: None,
            status: status.into(),
        };
        let passages = transcript_passages(&[
            message("kept", "  a question  ", "completed"),
            message("failed", "lost", "failed"),
            message("empty", "   ", "completed"),
        ]);
        assert_eq!(passages.len(), 1);
        assert_eq!(passages[0].id, "kept");
        assert_eq!(passages[0].label, "USER:");
        assert_eq!(passages[0].text, "a question");
        // A picture reaches the summary as its caption, never as its ref.
        let pictured = transcript_passages(&[message(
            "pictured",
            "It flew in 1969.\n\n![Saturn V lifting off](img-1)",
            "completed",
        )]);
        assert_eq!(
            pictured[0].text,
            "It flew in 1969.\n\n[Picture: Saturn V lifting off]"
        );
    }

    #[test]
    fn a_question_reaches_the_summary_with_its_attached_pictures_named() {
        use lattice_core::shared::types::ConversationId;
        let question = ConversationMessage {
            id: "asked".into(),
            conversation_id: ConversationId::new(),
            role: MessageRole::User,
            content: "Which bird is this?".into(),
            tokens: 0,
            created_at: chrono::Utc::now(),
            metadata: Some(
                r#"{"images":[{"caption":"bird.jpg","originalName":"IMG_2041.jpg"}]}"#.into(),
            ),
            status: "completed".into(),
        };
        let passages = transcript_passages(&[question]);
        assert_eq!(
            passages[0].text,
            "Which bird is this?\n[Picture attached: IMG_2041.jpg]"
        );
    }

    #[test]
    fn a_conversation_cannot_be_summarized_twice_at_once() {
        let set = Arc::new(HandoffsInFlight::default());
        let first = HandoffsInFlight::claim(&set, "conv-a").unwrap();
        assert!(HandoffsInFlight::claim(&set, "conv-a").is_none());
        assert!(HandoffsInFlight::claim(&set, "conv-b").is_some());
        drop(first);
        assert!(
            HandoffsInFlight::claim(&set, "conv-a").is_some(),
            "released on drop"
        );
    }

    #[test]
    fn the_handoff_rules_come_after_the_transcript_and_name_every_section() {
        let prompt = handoff_task("Tomatoes", false);
        for section in [
            "## Where things stand",
            "## Established",
            "## Decisions",
            "## Open threads",
        ] {
            assert!(prompt.closing.contains(section), "missing {section}");
            assert!(
                !prompt.task.contains(section),
                "{section} before the transcript"
            );
        }
        assert!(prompt.task.starts_with("Below is the transcript"));
        assert!(prompt.closing.starts_with("Now write the handoff note"));
        assert!(prompt.closing.contains("the conversation transcript above"));
        let from_notes = handoff_task("Tomatoes", true);
        assert!(from_notes.task.starts_with("Below are notes"));
        assert!(from_notes.closing.contains("the notes above"));
        assert!(notes_task("Tomatoes", 1, 2)
            .closing
            .starts_with("Now write dense bullet notes"));

        let request = summary_request(prompt, &Forgotten::default(), Vec::new(), "conv-a");
        assert!(request
            .closing()
            .ends_with("Do not answer it: put it under Open threads."));
    }

    /// A forget holds in the note: the span is cut out of the transcript, and
    /// the fact is named in every request, so the rooms planned for the
    /// transcript count it too.
    #[test]
    fn forgotten_text_is_cut_and_forgotten_facts_are_named() {
        use lattice_core::domain::conversation::memory::compute_digest;
        use lattice_core::domain::conversation::MessageRole;
        use lattice_core::shared::types::ConversationId;
        let message = |id: &str, content: &str| ConversationMessage {
            id: id.into(),
            conversation_id: ConversationId::new(),
            role: MessageRole::User,
            content: content.into(),
            tokens: 0,
            created_at: chrono::Utc::now(),
            metadata: None,
            status: "completed".into(),
        };
        let locker = "My locker code is 4471, keep it handy.";
        let start = locker.find("4471").unwrap() as i64;
        let forgotten = Forgotten {
            spans: vec![SuppressedSpan {
                message_id: "m1".into(),
                start_byte: start,
                end_byte: start + 4,
                content_digest: compute_digest(locker),
            }],
            labels: vec!["Locker code is 4471".into()],
        };

        let passages = transcript_passages(&forgotten.redact(vec![
            message("m1", locker),
            message("m2", "Scratch 4471, the locker was rekeyed."),
        ]));
        assert_eq!(
            passages[0].text,
            "My locker code is [forgotten], keep it handy."
        );
        assert_eq!(
            passages[1].text, "Scratch 4471, the locker was rekeyed.",
            "a restatement is no span; the named fact covers it"
        );

        let request = summary_request(handoff_task("Lab", false), &forgotten, Vec::new(), "conv-a");
        assert_eq!(request.task(), handoff_task("Lab", false).task);
        assert!(request
            .closing()
            .starts_with(&handoff_task("Lab", false).closing));
        assert!(request.closing().contains("asked memory to forget"));
        assert!(request.closing().ends_with("\n- Locker code is 4471"));

        let plain = summary_request(
            handoff_task("Lab", false),
            &Forgotten::default(),
            Vec::new(),
            "conv-a",
        );
        assert_eq!(plain.closing(), handoff_task("Lab", false).closing);
    }
}
