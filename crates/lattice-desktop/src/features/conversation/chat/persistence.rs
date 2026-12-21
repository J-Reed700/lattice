use crate::features::conversation::chat::ports::{ChatRuntime, MemoryVector};
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::services::harness::turn_work_summary::{
    TurnWorkSummary, WORK_SUMMARY_METADATA_KEY,
};
use lattice_core::shared::error::{AppError, Result};
use std::sync::Arc;
use tracing::{debug, warn};

use super::reply_text::ReplyText;
use super::{ChatResponse, ChatTurn, ConversationMessage, RetrievalTraceDto, TurnRecordDto};

#[derive(Debug, Clone)]
struct MemoryToIndex {
    message_id: String,
    role: String,
    content: String,
}

/// What the reader attached to the question being saved.
pub(super) struct QuestionAttachments<'a> {
    pub(super) names: &'a [String],
    pub(super) document_ids: &'a [String],
    /// Staged pictures, claimed by the saved message.
    pub(super) image_ids: &'a [String],
    /// Whether the model is shown them; `false` puts a "Not shown" note on
    /// the message's pictures.
    pub(super) pictures_seen: bool,
}

pub(super) async fn persist_user_message_pending(
    container: &dyn ChatRuntime,
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    conversation_id: &str,
    request_id: &str,
    user_message: &str,
    attachments: QuestionAttachments<'_>,
    llm: &Arc<dyn lattice_core::application::ports::LLMPort>,
) -> Result<(String, usize)> {
    let message_tokens = llm.count_tokens(user_message);
    // The files this turn brought into the conversation, stamped on the message
    // so history shows where they entered. The names draw the chips; the ids
    // are what a regenerate re-reads, so the second run of a turn sees the same
    // files the first one did.
    let mut payload = serde_json::Map::new();
    payload.insert("requestId".to_string(), serde_json::json!(request_id));
    if !attachments.names.is_empty() {
        payload.insert(
            "attachments".to_string(),
            serde_json::json!(attachments.names),
        );
    }
    if !attachments.document_ids.is_empty() {
        payload.insert(
            "attachmentDocumentIds".to_string(),
            serde_json::json!(attachments.document_ids),
        );
    }
    let metadata = Some(serde_json::Value::Object(payload).to_string());
    let user_msg = conv_service
        .add_message_with_metadata(
            conversation_id,
            lattice_core::domain::conversation::MessageRole::User,
            user_message.to_string(),
            message_tokens as i64,
            "pending".to_string(),
            metadata,
        )
        .await?;
    if !attachments.image_ids.is_empty() {
        claim_question_pictures(
            container,
            conv_service,
            conversation_id,
            request_id,
            &user_msg.id,
            &attachments,
        )
        .await;
    }

    Ok((user_msg.id, message_tokens))
}

/// Give the saved question its staged pictures and record them in
/// `metadata.images`, with `metadata.picturesSeen`. A failure is logged, not
/// returned: the question is saved, and the unclaimed drafts are swept at the
/// next start.
async fn claim_question_pictures(
    container: &dyn ChatRuntime,
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    conversation_id: &str,
    request_id: &str,
    message_id: &str,
    attachments: &QuestionAttachments<'_>,
) {
    let claimed = match container
        .chat_images()
        .attach_ids_to_message(
            conversation_id,
            attachments.image_ids,
            message_id,
            request_id,
        )
        .await
    {
        Ok(claimed) if !claimed.is_empty() => claimed,
        Ok(_) => return,
        Err(error) => {
            warn!(%error, request_id, "Could not attach the question's pictures");
            return;
        }
    };
    if let Err(error) = conv_service
        .set_message_metadata_fields(
            message_id,
            vec![
                ("images".to_string(), serde_json::json!(claimed)),
                (
                    "picturesSeen".to_string(),
                    serde_json::json!(attachments.pictures_seen),
                ),
            ],
        )
        .await
    {
        warn!(%error, request_id, "Could not record the question's pictures");
    }
}

/// The answer as it is saved: its text, the sources it cites, and what the
/// message's metadata carries beside them.
pub(super) struct FinishedAnswer {
    pub(super) reply: ReplyText,
    pub(super) sources: Vec<SourceDto>,
    pub(super) verification: Option<serde_json::Value>,
    pub(super) memory_usage: Option<serde_json::Value>,
    pub(super) retrieval_trace: Option<RetrievalTraceDto>,
    pub(super) turn_record: Option<TurnRecordDto>,
    /// The turn's plan asking for the working summary to be refolded, passed
    /// on to consolidation.
    pub(super) summary_refold: Option<lattice_core::domain::conversation::memory::SummaryRefold>,
    /// Compact cross-turn working-state summary of tool calls made in this turn.
    pub(super) work_summary: Option<TurnWorkSummary>,
}

/// The saved answer: the turn's response, the answer's message id, and the
/// cited pages still to capture.
pub(super) struct SavedAnswer {
    pub(super) response: ChatResponse,
    pub(super) message_id: String,
    /// Cited pages this conversation has no archive of. The answer was saved
    /// with a pending capture marker when this is not empty.
    pub(super) uncaptured: Vec<super::source_snapshots::UncapturedPage>,
}

/// Save `answer` against the question saved as `user_message_id`, and return
/// the turn's response with the answer's message id.
pub(super) async fn finalize_successful_turn(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    user_message_id: &str,
    message_tokens: usize,
    context_len: usize,
    answer: FinishedAnswer,
) -> Result<SavedAnswer> {
    let ChatTurn {
        conv_service,
        conversation_id,
        request_id,
        message: user_message,
        llm,
        ..
    } = turn;
    let FinishedAnswer {
        reply,
        mut sources,
        verification: verification_metadata,
        memory_usage,
        retrieval_trace,
        turn_record,
        summary_refold,
        work_summary,
    } = answer;
    // Pages already archived are attached now; a cited page never read is
    // captured after the answer is saved and returned, so a slow site cannot
    // hold the answer back.
    let uncaptured = super::source_snapshots::attach_archived_snapshots(
        container,
        conversation_id,
        &reply,
        &mut sources,
    )
    .await;
    let assistant_response = reply.text.clone();
    let response_tokens = llm.count_tokens(&assistant_response);

    let mut metadata_payload = serde_json::Map::new();
    metadata_payload.insert("references".to_string(), reply.metadata());
    if !sources.is_empty() {
        metadata_payload.insert("sources".to_string(), serde_json::json!(&sources));
    }
    if !uncaptured.is_empty() {
        metadata_payload.insert(
            super::source_snapshots::CAPTURE_KEY.to_string(),
            super::source_snapshots::pending_capture(),
        );
    }
    if let Some(memory) = memory_usage {
        metadata_payload.insert("memory".into(), memory);
    }
    if let Some(verification) = verification_metadata {
        metadata_payload.insert("verification".to_string(), verification);
    }
    // Persisted so the "Searched N documents" line survives a reload. Absent
    // when retrieval never ran; older messages have no key at all, which the
    // frontend must read as "no trace", never as zeros.
    if let Some(trace) = retrieval_trace {
        metadata_payload.insert("retrieval".to_string(), serde_json::json!(trace));
    }
    // What the turn did, in the same shape the reader watched it happen. Absent
    // on every message written before the record existed, and on a turn that
    // recorded nothing at all; absent is "no record", never an empty timeline.
    if let Some(record) = turn_record {
        metadata_payload.insert("turn".to_string(), serde_json::json!(record));
    }
    if let Some(summary) = work_summary.filter(|summary| !summary.is_empty()) {
        metadata_payload.insert(
            WORK_SUMMARY_METADATA_KEY.to_string(),
            serde_json::json!(summary),
        );
    }
    let metadata = if metadata_payload.is_empty() {
        None
    } else {
        serde_json::to_string(&serde_json::Value::Object(metadata_payload)).ok()
    };

    let saved = match commit_turn(
        conv_service,
        conversation_id,
        user_message_id,
        assistant_response.clone(),
        response_tokens as i64,
        metadata,
    )
    .await
    {
        Ok(message) => message,
        Err(error) => {
            release_turn_images(container, request_id).await;
            return Err(error);
        }
    };
    let mut assistant_msg = saved;
    attach_turn_images(container, conv_service, request_id, &mut assistant_msg).await;

    record_cited_web_sources(container, conversation_id, &sources).await;
    container.consolidate_after_turn(conversation_id.to_string(), summary_refold);

    spawn_memory_indexing(
        container.share(),
        conversation_id.to_string(),
        vec![
            MemoryToIndex {
                message_id: user_message_id.to_string(),
                role: "user".to_string(),
                content: user_message.to_string(),
            },
            MemoryToIndex {
                message_id: assistant_msg.id.clone(),
                role: "assistant".to_string(),
                content: reply.without_references(),
            },
        ],
    );

    let messages = turn_transcript(
        super::transcript::shown_messages(container, conv_service, conversation_id).await,
        user_message_id,
        user_message,
        message_tokens,
        &assistant_msg,
        &reply,
    );

    Ok(SavedAnswer {
        response: ChatResponse {
            conversation_id: conversation_id.to_string(),
            message: assistant_response,
            messages,
            context_used: context_len,
            sources,
            timing_metrics: None,
        },
        message_id: assistant_msg.id,
        uncaptured,
    })
}

/// Commits the answer and settles the question in one step, or marks the
/// question failed so it never stays `pending`.
async fn commit_turn(
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    conversation_id: &str,
    user_message_id: &str,
    content: String,
    tokens: i64,
    metadata: Option<String>,
) -> Result<lattice_core::domain::conversation::ConversationMessage> {
    match conv_service
        .complete_turn(conversation_id, user_message_id, content, tokens, metadata)
        .await
    {
        Ok(message) => Ok(message),
        Err(error) => {
            let reason = human_readable_error(&error);
            mark_user_message_failed_with_reason(conv_service, user_message_id, Some(&reason))
                .await;
            Err(error)
        }
    }
}

/// Persists a partial assistant reply produced before the user stopped the turn,
/// or marks the unanswered user question failed with `"cancelled": true` when no
/// assistant text was emitted.
pub(super) async fn finalize_cancelled_partial_turn(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    user_message_id: &str,
    reply: ReplyText,
    sources: Vec<SourceDto>,
    memory_usage: Option<serde_json::Value>,
    retrieval_trace: Option<RetrievalTraceDto>,
    turn_record: Option<TurnRecordDto>,
) -> Result<()> {
    let ChatTurn {
        conv_service,
        conversation_id,
        request_id,
        llm,
        ..
    } = turn;
    let assistant_response = reply.text.clone();
    if assistant_response.trim().is_empty() {
        mark_user_message_cancelled(conv_service, user_message_id).await;
        return Ok(());
    }
    let response_tokens = llm.count_tokens(&assistant_response);
    let mut metadata_payload = serde_json::Map::new();
    metadata_payload.insert("references".to_string(), reply.metadata());
    metadata_payload.insert("cancelled".to_string(), serde_json::json!(true));
    if !sources.is_empty() {
        metadata_payload.insert("sources".to_string(), serde_json::json!(&sources));
    }
    if let Some(memory) = memory_usage {
        metadata_payload.insert("memory".into(), memory);
    }
    if let Some(trace) = retrieval_trace {
        metadata_payload.insert("retrieval".to_string(), serde_json::json!(trace));
    }
    if let Some(record) = turn_record {
        metadata_payload.insert("turn".to_string(), serde_json::json!(record));
    }
    let metadata = serde_json::to_string(&serde_json::Value::Object(metadata_payload)).ok();

    let mut assistant_msg = match commit_turn(
        conv_service,
        conversation_id,
        user_message_id,
        assistant_response,
        response_tokens as i64,
        metadata,
    )
    .await
    {
        Ok(message) => message,
        Err(error) => {
            release_turn_images(container, request_id).await;
            return Err(error);
        }
    };
    if let Err(error) = conv_service
        .set_message_metadata_fields(
            user_message_id,
            vec![("cancelled".to_string(), serde_json::json!(true))],
        )
        .await
    {
        warn!(%error, "Failed to mark stopped user message metadata as cancelled");
    }
    attach_turn_images(container, conv_service, request_id, &mut assistant_msg).await;
    record_cited_web_sources(container, conversation_id, &sources).await;
    Ok(())
}

/// The conversation as it stands after the commit. The answer is already
/// saved, so a failed read returns what the turn itself wrote rather than
/// failing the turn.
fn turn_transcript(
    read: Result<Vec<ConversationMessage>>,
    user_message_id: &str,
    user_message: &str,
    message_tokens: usize,
    answer: &lattice_core::domain::conversation::ConversationMessage,
    reply: &ReplyText,
) -> Vec<ConversationMessage> {
    match read {
        Ok(messages) => messages,
        Err(error) => {
            warn!(%error, "Answer saved but the conversation could not be re-read; returning this turn only");
            let pieces = super::transcript::pieces_of(answer.metadata.as_deref(), reply);
            let answer = ConversationMessage::of(answer, Some(pieces));
            let question = ConversationMessage {
                id: user_message_id.to_string(),
                role: "user".to_string(),
                content: user_message.to_string(),
                tokens: message_tokens as i64,
                status: "completed".to_string(),
                metadata: None,
                reply: None,
                ..answer.clone()
            };
            vec![question, answer]
        }
    }
}

/// Keeps the pages a turn cited as context for the turns that follow, which
/// assemble their context from `conversation_web_sources`. Failure is logged
/// and dropped: losing later context must not retract this answer.
async fn record_cited_web_sources(
    container: &dyn ChatRuntime,
    conversation_id: &str,
    sources: &[SourceDto],
) {
    let repository = container.chat_records();

    let keepable = cited_web_sources(sources);
    let recorded = keepable.len();
    for source in keepable {
        if let Err(error) = repository
            .add_cited_web_source(
                conversation_id,
                source.url,
                source.title,
                source.excerpt,
                Some(source.score),
            )
            .await
        {
            warn!(
                conversation_id = conversation_id,
                error = %error,
                "Failed to keep a cited web source as conversation context"
            );
            return;
        }
    }

    if recorded > 0 {
        debug!(
            conversation_id = conversation_id,
            recorded, "Kept this turn's web citations as conversation context"
        );
    }
}

/// One web page a turn cited, in the shape the conversation keeps it.
#[derive(Debug, PartialEq)]
struct CitedWebSource {
    url: String,
    title: Option<String>,
    excerpt: Option<String>,
    score: f32,
}

/// Pick the web pages worth carrying forward out of a turn's citations.
///
/// Document sources are left alone: they are already reachable by searching the
/// vault, and a copy here would compete with the passage that has a citation
/// number. Two citations of one URL become one row, because the store is keyed
/// by URL and the second would only overwrite the first.
fn cited_web_sources(sources: &[SourceDto]) -> Vec<CitedWebSource> {
    use crate::features::conversation::chat::retrieval::WEB_SOURCE_PREFIX;

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut keepable: Vec<CitedWebSource> = Vec::new();
    // Every cited page is kept: a source the answer cited is evidence the next
    // turn may need, and what the next prompt has room for is decided where
    // that prompt is assembled, not by a count here.
    for source in sources {
        // `file_path` holds the page URL for a web source; `document_id` is the
        // same URL behind a prefix and is what marks it as one.
        if !source.document_id.starts_with(WEB_SOURCE_PREFIX) {
            continue;
        }
        let url = source.file_path.trim();
        if url.is_empty() || !seen.insert(url.to_ascii_lowercase()) {
            continue;
        }
        keepable.push(CitedWebSource {
            url: url.to_string(),
            // A result with no title carries its own URL as the file name;
            // storing that as a title would render the link twice.
            title: Some(source.file_name.trim())
                .filter(|value| !value.is_empty() && *value != url)
                .map(ToOwned::to_owned),
            // The pointer the sources panel shows, not the page, which is archived
            // whole beside this row (`content`). A search result's pointer is its
            // snippet.
            excerpt: source
                .excerpt
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .or_else(|| Some(source.content.trim()).filter(|value| !value.is_empty()))
                .map(ToOwned::to_owned),
            score: source.score,
        });
    }
    keepable
}

/// Attaches the pictures the saved answer shows, releases the rest of what the
/// turn stored, and writes the attached ones to `metadata.images` here and on
/// `message`. A failure is logged, not returned; the startup sweep removes
/// what stayed leased.
async fn attach_turn_images(
    container: &dyn ChatRuntime,
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    request_id: &str,
    message: &mut lattice_core::domain::conversation::ConversationMessage,
) {
    let refs = lattice_core::shared::markdown_media::image_refs(&message.content);
    let attached = match container
        .chat_images()
        .attach_to_message(request_id, &message.id, &refs)
        .await
    {
        Ok(attached) => attached,
        Err(error) => {
            warn!(%error, request_id, "Could not attach the answer's pictures");
            return;
        }
    };
    if attached.is_empty() {
        return;
    }
    let images = serde_json::json!(attached);
    if let Err(error) = conv_service
        .set_message_metadata_fields(&message.id, vec![("images".to_string(), images.clone())])
        .await
    {
        warn!(%error, request_id, "Could not record the answer's pictures");
        return;
    }
    let mut metadata = message
        .metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| match value {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    metadata.insert("images".to_string(), images);
    message.metadata = Some(serde_json::Value::Object(metadata).to_string());
}

/// Release what a turn that saved no answer stored: it failed, was stopped,
/// or its answer could not be committed. Logged, never returned, so the
/// turn's own error is the one reported.
pub(super) async fn release_turn_images(container: &dyn ChatRuntime, request_id: &str) {
    if let Err(error) = container.chat_images().release_request(request_id).await {
        warn!(%error, request_id, "Could not release the turn's pictures");
    }
}

/// Extracts the same human-readable error text the IPC layer exposes so it
/// can be persisted in message metadata without leaking raw internals.
pub(crate) fn human_readable_error(error: &AppError) -> String {
    let api = lattice_core::shared::ipc::ApiError::from(error.clone());
    match api
        .details
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(details) => details.to_string(),
        None => api.message,
    }
}

#[cfg(test)]
pub(super) async fn mark_user_message_failed(
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    user_message_id: &str,
) {
    mark_user_message_failed_with_reason(conv_service, user_message_id, None).await;
}

pub(crate) async fn mark_user_message_failed_with_reason(
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    user_message_id: &str,
    reason: Option<&str>,
) {
    if let Err(e) = conv_service.fail_pending_turn(user_message_id).await {
        warn!("Failed to update message status to 'failed': {}", e);
        return;
    }
    if let Some(reason) = reason.map(str::trim).filter(|value| !value.is_empty()) {
        if let Err(e) = conv_service
            .set_message_metadata_fields(
                user_message_id,
                vec![("error".to_string(), serde_json::json!(reason))],
            )
            .await
        {
            warn!("Failed to record message failure reason: {}", e);
        }
    }
}

/// Marks a stopped turn's unanswered pending user message failed (preserving
/// existing metadata like `requestId` and recording `"cancelled": true`) so it
/// does not enter future prompt context, offers "Try again", and renders as
/// stopped rather than `"Message didn't send"`.
pub(super) async fn mark_user_message_cancelled(
    conv_service: &Arc<dyn crate::features::conversation::ConversationServiceTrait>,
    user_message_id: &str,
) {
    if let Err(e) = conv_service.fail_pending_turn(user_message_id).await {
        warn!(
            "Failed to update stopped user message status to 'failed': {}",
            e
        );
        return;
    }
    if let Err(e) = conv_service
        .set_message_metadata_fields(
            user_message_id,
            vec![("cancelled".to_string(), serde_json::json!(true))],
        )
        .await
    {
        warn!("Failed to record cancelled metadata on user message: {}", e);
    }
}

fn spawn_memory_indexing(
    container: Arc<dyn ChatRuntime>,
    conversation_id: String,
    memories: Vec<MemoryToIndex>,
) {
    let background = container.background();
    let cancel = background.token();
    background.spawn(async move {
        let loaded = tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            result = container.get_or_load_embedding() => result,
        };
        let embedding_service = match loaded {
            Ok(service) => service,
            Err(e) => {
                warn!(
                    conversation_id = conversation_id.as_str(),
                    error = %e,
                    "Skipping memory indexing (embedding service unavailable)"
                );
                return;
            }
        };

        let embedding_model = embedding_service.model_identity();

        for memory in memories {
            if memory.content.trim().is_empty() {
                continue;
            }

            let embedded = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                result = embed_memory(embedding_service.as_ref(), &memory.content) => result,
            };
            let embedding = match embedded {
                Ok(value) => value,
                Err(e) => {
                    warn!(
                        conversation_id = conversation_id.as_str(),
                        message_id = memory.message_id.as_str(),
                        error = %e,
                        "Failed to embed conversation memory"
                    );
                    continue;
                }
            };

            let embedding_blob = embedding_to_blob(&embedding);
            let dimension = embedding.len() as i64;
            let memory_id = uuid::Uuid::new_v4().to_string();
            let created_at = chrono::Utc::now().to_rfc3339();

            let insert_result = container
                .chat_records()
                .persist_memory_vector(MemoryVector {
                    conversation_id: &conversation_id,
                    vector_id: &memory_id,
                    message_id: &memory.message_id,
                    role: &memory.role,
                    content: &memory.content,
                    embedding: embedding_blob,
                    dimension,
                    embedding_model: &embedding_model,
                    created_at: &created_at,
                })
                .await;

            if let Err(e) = insert_result {
                warn!(
                    conversation_id = conversation_id.as_str(),
                    message_id = memory.message_id.as_str(),
                    error = %e,
                    "Failed to persist conversation memory vector"
                );
            }
        }
    });
}

fn embedding_to_blob(embedding: &[f32]) -> Vec<u8> {
    lattice_core::shared::persistence::embedding_encoding::encode_embedding(embedding)
}

/// Keep the per-message vector while respecting the active model's token budget.
/// Every passage contributes; long answers are never silently truncated.
async fn embed_memory(
    service: &dyn lattice_core::application::ports::EmbeddingPort,
    content: &str,
) -> Result<Vec<f32>> {
    let chunks = service.split_text(content, "").await?;
    if chunks.is_empty() {
        return Err(AppError::InvalidInput(
            "Cannot embed empty conversation memory".into(),
        ));
    }
    let mut sum = vec![0.0_f64; service.dimension()];
    // Process one passage at a time to bound inference memory for long answers.
    for chunk in &chunks {
        let vector = service.embed_single(&chunk.text).await?;
        if vector.len() != sum.len() || vector.iter().any(|value| !value.is_finite()) {
            return Err(AppError::InvalidInput(
                "Invalid conversation memory embedding".into(),
            ));
        }
        if chunks.len() == 1 {
            return Ok(vector);
        }
        let weight = chunk.token_count.max(1) as f64;
        for (total, value) in sum.iter_mut().zip(vector) {
            *total += value as f64 * weight;
        }
    }
    let norm = sum.iter().map(|value| value * value).sum::<f64>().sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return Err(AppError::InvalidInput(
            "Invalid conversation memory embedding norm".into(),
        ));
    }
    Ok(sum.into_iter().map(|value| (value / norm) as f32).collect())
}

#[cfg(test)]
mod memory_embedding_tests;

#[cfg(test)]
mod cited_web_source_tests;

/// Explicit user memory notes use the same embedding writer as chat turns.
pub(crate) fn index_memory_note(
    container: Arc<dyn ChatRuntime>,
    conversation_id: String,
    message_id: String,
    content: String,
) {
    spawn_memory_indexing(
        container,
        conversation_id,
        vec![MemoryToIndex {
            message_id,
            role: "user".into(),
            content,
        }],
    );
}

#[cfg(test)]
mod turn_commit_tests;
