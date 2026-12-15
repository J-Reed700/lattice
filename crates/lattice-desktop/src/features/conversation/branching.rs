//! Conversation branching and regeneration workflows.
use super::branching_dto::*;
use super::chat::{
    chat_with_conversation_impl as run_chat_with_conversation_impl, ChatResponse,
    MessageAttachments, ToolPreferences,
};
use crate::features::conversation::chat::ports::{ChatRuntime, ConversationBranches};
use crate::features::conversation::code_tangent::CodeAnchor;
use crate::features::conversation::tangent_dto::{
    CodeTangentSummaryDto, ConversationTangentDto, CreateCodeTangentRequestDto,
    CreateTangentRequestDto, ListCodeTangentSummariesRequestDto, ListCodeTangentsRequestDto,
};
use lattice_core::application::contracts::images::ChatImageDto;
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::{error::AppError, ipc::ApiError};

pub async fn create_conversation_tangent_impl(
    request: CreateTangentRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<ConversationTangentDto, ApiError> {
    let tangent = runtime
        .conversation_branches()
        .create_tangent(request)
        .await
        .map_err(ApiError::from)?;
    copy_branch_pictures(runtime, &tangent.conversation_id).await;
    Ok(tangent)
}

/// Opens a tangent on a range of code. The range is checked here, before the
/// store is asked to write anything, so a range that breaks a rule never
/// reaches the database.
pub async fn create_conversation_code_tangent_impl(
    request: CreateCodeTangentRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<ConversationTangentDto, ApiError> {
    create_code_tangent(runtime.conversation_branches().as_ref(), request).await
}

async fn create_code_tangent(
    branches: &dyn ConversationBranches,
    request: CreateCodeTangentRequestDto,
) -> Result<ConversationTangentDto, ApiError> {
    let anchor = CodeAnchor::try_from(request.anchor)
        .map_err(|error| ApiError::from(AppError::InvalidInput(error.to_string())))?;
    branches
        .create_code_tangent(&request.parent_conversation_id, &anchor)
        .await
        .map_err(ApiError::from)
}

/// The tangents on one file of a repository.
pub async fn list_code_tangents_impl(
    request: ListCodeTangentsRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<Vec<ConversationTangentDto>, ApiError> {
    runtime
        .conversation_branches()
        .list_code_tangents(&request.root, &request.path)
        .await
        .map_err(ApiError::from)
}

/// How many tangents each file of a repository has, for a list of files.
pub async fn list_code_tangent_summaries_impl(
    request: ListCodeTangentSummariesRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<Vec<CodeTangentSummaryDto>, ApiError> {
    runtime
        .conversation_branches()
        .code_tangent_summaries(&request.root)
        .await
        .map_err(ApiError::from)
}

/// Give a branch its own copies of the pictures its copied messages show,
/// and point their `metadata.images` at them, so deleting the conversation
/// it came from leaves them intact. A failure is logged: the branch exists,
/// and a picture not copied shows from the original while that exists.
async fn copy_branch_pictures(runtime: &dyn ChatRuntime, conversation_id: &str) {
    use lattice_core::application::ports::CopiedMessage;

    let messages = match runtime
        .conversation_branches()
        .get_messages(conversation_id)
        .await
    {
        Ok(messages) => messages,
        Err(error) => {
            tracing::warn!(%error, "Could not read a branch to copy its pictures");
            return;
        }
    };
    let shown: Vec<(String, Vec<ChatImageDto>)> = messages
        .iter()
        .filter_map(|message| {
            let metadata: serde_json::Value =
                serde_json::from_str(message.metadata.as_deref()?).ok()?;
            let images: Vec<ChatImageDto> =
                serde_json::from_value(metadata.get("images")?.clone()).ok()?;
            (!images.is_empty()).then(|| (message.id.clone(), images))
        })
        .collect();
    if shown.is_empty() {
        return;
    }
    let copies: Vec<CopiedMessage> = shown
        .iter()
        .map(|(message_id, images)| CopiedMessage {
            message_id: message_id.clone(),
            image_ids: images.iter().map(|image| image.id.clone()).collect(),
        })
        .collect();
    let copied: std::collections::HashMap<String, Vec<ChatImageDto>> = match runtime
        .chat_images()
        .copy_for_messages(conversation_id, &copies)
        .await
    {
        Ok(copied) => copied.into_iter().collect(),
        Err(error) => {
            tracing::warn!(%error, "Could not copy a branch's pictures");
            return;
        }
    };
    let conversations = runtime.conversation_service();
    for (message_id, originals) in shown {
        let Some(copies) = copied.get(&message_id) else {
            continue;
        };
        let images: Vec<ChatImageDto> = originals
            .into_iter()
            .map(|original| {
                copies
                    .iter()
                    .find(|copy| copy.r#ref == original.r#ref)
                    .cloned()
                    .unwrap_or(original)
            })
            .collect();
        if let Err(error) = conversations
            .set_message_metadata_fields(
                &message_id,
                vec![("images".to_string(), serde_json::json!(images))],
            )
            .await
        {
            tracing::warn!(%error, "Could not point a branch message at its pictures");
        }
    }
}

pub async fn list_conversation_tangents_impl(
    conversation_id: String,
    runtime: &dyn ChatRuntime,
) -> Result<Vec<ConversationTangentDto>, ApiError> {
    runtime
        .conversation_branches()
        .list_tangents(&conversation_id)
        .await
        .map_err(ApiError::from)
}

pub async fn promote_conversation_tangent_impl(
    conversation_id: String,
    runtime: &dyn ChatRuntime,
) -> Result<crate::features::conversation::dto::ConversationDto, ApiError> {
    let branches = runtime.conversation_branches();
    let new_id = branches
        .promote_tangent(&conversation_id)
        .await
        .map_err(ApiError::from)?;
    copy_branch_pictures(runtime, &new_id).await;
    let conversation = branches
        .find_by_id(&new_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::from(AppError::NotFound(
                "Copied conversation no longer exists.".into(),
            ))
        })?;
    branches
        .project_conversation(&conversation)
        .await
        .map_err(ApiError::from)
}

/// Free the picture files of messages a truncate or regenerate deleted.
/// Their rows went with the messages by cascade, which recorded the files as
/// let go of; they go now rather than at the next start's sweep. A failure is
/// logged: the sweep collects what is left.
fn remove_unclaimed_pictures(runtime: &dyn ChatRuntime) {
    let images = runtime.chat_images();
    runtime.background().spawn(async move {
        if let Err(error) = images.remove_unclaimed_files().await {
            tracing::warn!(%error, "Could not remove the pictures of deleted messages");
        }
    });
}

pub async fn truncate_conversation_after_impl(
    request: TruncateConversationAfterRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<TruncateConversationAfterResponseDto, ApiError> {
    let branches = runtime.conversation_branches();

    let deleted = branches
        .truncate_after(
            &request.conversation_id,
            &request.message_id,
            request.inclusive,
        )
        .await
        .map_err(ApiError::from)?;
    if deleted > 0 {
        remove_unclaimed_pictures(runtime);
    }

    let messages = crate::features::conversation::chat::transcript::shown_messages(
        runtime,
        &runtime.conversation_service(),
        &request.conversation_id,
    )
    .await
    .map_err(ApiError::from)?;

    Ok(TruncateConversationAfterResponseDto {
        conversation_id: request.conversation_id,
        deleted_count: deleted as u32,
        messages,
    })
}

pub async fn fork_conversation_impl(
    request: ForkConversationRequestDto,
    runtime: &dyn ChatRuntime,
) -> Result<ForkConversationResponseDto, ApiError> {
    let branches = runtime.conversation_branches();

    let source = branches
        .find_by_id(&request.conversation_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::from(AppError::NotFound(format!(
                "Conversation {} not found",
                request.conversation_id
            )))
        })?;

    let new_title = format!("{} · branch", source.title);
    let new_id = uuid::Uuid::new_v4().to_string();

    let (new_id, copied) = branches
        .fork(
            &request.conversation_id,
            request.up_to_message_id.as_deref(),
            &new_id,
            &new_title,
        )
        .await
        .map_err(ApiError::from)?;
    copy_branch_pictures(runtime, &new_id).await;

    let created = branches
        .find_by_id(&new_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::from(AppError::InvalidState(
                "The branch was created but could not be read back.".to_string(),
            ))
        })?;

    Ok(ForkConversationResponseDto {
        conversation: branches
            .project_conversation(&created)
            .await
            .map_err(ApiError::from)?,
        copied_message_count: copied,
    })
}

/// `model` answers this regeneration only; the chat's choice is untouched.
pub async fn regenerate_response_impl(
    runtime: &dyn ChatRuntime,
    conversation_id: String,
    tool_preferences: Option<ToolPreferences>,
    request_id: Option<String>,
    model: Option<ModelRef>,
    window: tauri::Window,
) -> Result<ChatResponse, ApiError> {
    let branches = runtime.conversation_branches();

    // The question's pictures go with its message when it is lifted, so
    // they are staged again first, as copies the new turn claims.
    let pictures = restage_question_pictures(runtime, &conversation_id).await;
    let lifted = branches.take_last_user_turn(&conversation_id).await;
    if !matches!(lifted, Ok(Some(_))) {
        release_pictures(runtime, &conversation_id, &pictures).await;
    }
    let (content, _tokens, metadata) = lifted.map_err(ApiError::from)?.ok_or_else(|| {
        ApiError::from(AppError::InvalidInput(
            "This conversation has nothing to regenerate.".to_string(),
        ))
    })?;
    // The answer being replaced is gone, and its pictures with it.
    remove_unclaimed_pictures(runtime);

    // The lifted message's attachment record travels with it, so a regenerate
    // shows the same files the original turn brought in — and, through the
    // ids, reads them again rather than answering the same question with the
    // files missing.
    let attachment_metadata = metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
    let string_list = |value: Option<&serde_json::Value>, key: &str| {
        value.and_then(|value| {
            value.get(key).and_then(|items| {
                items.as_array().map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry.as_str().map(str::to_string))
                        .collect::<Vec<String>>()
                })
            })
        })
    };
    let attachment_names = string_list(attachment_metadata.as_ref(), "attachments");
    let attachment_document_ids =
        string_list(attachment_metadata.as_ref(), "attachmentDocumentIds");
    let image_ids: Vec<String> = pictures.iter().map(|picture| picture.id.clone()).collect();
    // A question put back after a failure shows the restaged copies.
    let metadata = with_pictures(metadata, &pictures);

    // How long the thread is without the question, so a failure can tell
    // whether the turn got as far as saving it again.
    // Unreadable means unknown, and an unknown thread gets the question back.
    let baseline = branches
        .get_messages(&conversation_id)
        .await
        .map(|messages| messages.len())
        .ok();

    let fut = run_chat_with_conversation_impl(
        runtime,
        Some(conversation_id.clone()),
        content.clone(),
        tool_preferences,
        None,
        request_id,
        MessageAttachments {
            names: attachment_names.unwrap_or_default(),
            document_ids: attachment_document_ids.unwrap_or_default(),
            image_ids: image_ids.clone(),
        },
        model,
        window,
    );

    match Box::pin(fut).await {
        Ok(response) => Ok(response),
        Err(error) => {
            let cancelled =
                crate::features::conversation::chat::cancellation::is_cancellation(&error);
            let error_reason = (!cancelled)
                .then(|| crate::features::conversation::chat::human_readable_error(&error));
            let restore_metadata =
                with_outcome_metadata(metadata, cancelled, error_reason.as_deref());
            let restored = restore_lifted_question(
                branches.as_ref(),
                &conversation_id,
                baseline,
                &content,
                restore_metadata.as_deref(),
            )
            .await;
            if let Some(message_id) = restored.filter(|_| !image_ids.is_empty()) {
                let claimed = runtime
                    .chat_images()
                    .attach_ids_to_message(
                        &conversation_id,
                        &image_ids,
                        &message_id,
                        &format!("restore:{message_id}"),
                    )
                    .await;
                if let Err(error) = claimed {
                    tracing::warn!(%error, "Could not give the restored question its pictures");
                }
            }
            Err(ApiError::from(error))
        }
    }
}

/// Fresh draft copies of the pictures the last question carries, so the
/// regenerated turn sees them again. A picture that cannot be copied is
/// logged and left out.
async fn restage_question_pictures(
    runtime: &dyn ChatRuntime,
    conversation_id: &str,
) -> Vec<ChatImageDto> {
    let Ok(messages) = runtime
        .conversation_branches()
        .get_messages(conversation_id)
        .await
    else {
        return Vec::new();
    };
    let Some(question) = messages
        .iter()
        .rev()
        .find(|message| message.role == lattice_core::domain::conversation::MessageRole::User)
    else {
        return Vec::new();
    };
    let ids: Vec<String> = question
        .metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|metadata| metadata.get("images").cloned())
        .and_then(|images| serde_json::from_value::<Vec<ChatImageDto>>(images).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|image| image.id)
        .collect();
    let images = runtime.chat_images();
    let mut restaged = Vec::with_capacity(ids.len());
    for id in ids {
        match images.restage(conversation_id, &id).await {
            Ok(copy) => restaged.push(copy),
            Err(error) => {
                tracing::warn!(%error, image_id = id.as_str(), "Could not keep a picture for the regenerate");
            }
        }
    }
    restaged
}

async fn release_pictures(
    runtime: &dyn ChatRuntime,
    conversation_id: &str,
    pictures: &[ChatImageDto],
) {
    if pictures.is_empty() {
        return;
    }
    let ids: Vec<String> = pictures.iter().map(|picture| picture.id.clone()).collect();
    if let Err(error) = runtime
        .chat_images()
        .release_images(conversation_id, &ids)
        .await
    {
        tracing::warn!(%error, "Could not release a regenerate's staged pictures");
    }
}

/// `metadata` with `images` replaced by `pictures`, when there are any.
fn with_pictures(metadata: Option<String>, pictures: &[ChatImageDto]) -> Option<String> {
    if pictures.is_empty() {
        return metadata;
    }
    let mut map = metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| match value {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    map.insert("images".to_string(), serde_json::json!(pictures));
    Some(serde_json::Value::Object(map).to_string())
}

fn with_outcome_metadata(
    metadata: Option<String>,
    cancelled: bool,
    error_reason: Option<&str>,
) -> Option<String> {
    if !cancelled && error_reason.is_none() {
        return metadata;
    }
    let mut map = metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| match value {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default();
    if cancelled {
        map.remove("error");
        map.insert("cancelled".to_string(), serde_json::json!(true));
    } else {
        map.remove("cancelled");
        if let Some(reason) = error_reason.map(str::trim).filter(|s| !s.is_empty()) {
            map.insert("error".to_string(), serde_json::json!(reason));
        }
    }
    Some(serde_json::Value::Object(map).to_string())
}

/// Puts a lifted question back on the thread after a failed or cancelled
/// regenerate, only when the turn ended before saving it again (the thread no
/// longer than when it was lifted). Returns the id of the question it put back,
/// if any.
async fn restore_lifted_question(
    branches: &dyn ConversationBranches,
    conversation_id: &str,
    baseline: Option<usize>,
    content: &str,
    metadata: Option<&str>,
) -> Option<String> {
    let Some(baseline) = baseline else {
        return insert_failed_question(branches, conversation_id, content, metadata).await;
    };
    let saved = match branches.get_messages(conversation_id).await {
        Ok(messages) => messages.len() > baseline,
        Err(error) => {
            tracing::warn!(
                error = %error,
                conversation_id,
                "Could not read the thread after a failed regenerate; restoring the question"
            );
            false
        }
    };
    if saved {
        return None;
    }
    insert_failed_question(branches, conversation_id, content, metadata).await
}

async fn insert_failed_question(
    branches: &dyn ConversationBranches,
    conversation_id: &str,
    content: &str,
    metadata: Option<&str>,
) -> Option<String> {
    match branches
        .add_message_with_status(
            conversation_id,
            lattice_core::domain::conversation::MessageRole::User,
            content,
            0,
            metadata,
            "failed",
        )
        .await
    {
        Ok(message) => Some(message.id),
        Err(persist_error) => {
            tracing::error!(
                error = %persist_error,
                conversation_id,
                "Failed to restore the user message after a failed regenerate"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversation::repository::{BranchRepository, ConversationRepository};
    use lattice_core::application::ports::conversation_copies::NothingKept;
    use lattice_core::shared::persistence::Database;

    async fn thread() -> (BranchRepository, String) {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        let db = Database::new(pool.clone());
        let id = ConversationRepository::new(db.clone())
            .create("Thread", None)
            .await
            .unwrap()
            .id
            .to_string();
        sqlx::query("UPDATE conversations SET explorer_root = '/work/lattice' WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        (
            BranchRepository::new(db, std::sync::Arc::new(NothingKept)),
            id,
        )
    }

    fn code_request(parent: &str, line_count: u32) -> CreateCodeTangentRequestDto {
        use crate::features::conversation::tangent_dto::{CodeAnchorDto, CodeSurfaceDto};
        CreateCodeTangentRequestDto {
            parent_conversation_id: parent.to_owned(),
            anchor: CodeAnchorDto {
                root: "/work/lattice".into(),
                path: "src/app.rs".into(),
                start_line: 40,
                line_count,
                revision: None,
                excerpt: "fn main() {}\n".into(),
                surface: CodeSurfaceDto::Explorer,
                review_id: None,
            },
        }
    }

    #[tokio::test]
    async fn a_range_that_breaks_a_rule_is_refused_in_words_and_writes_nothing() {
        let (repo, id) = thread().await;

        let error = create_code_tangent(&repo, code_request(&id, 0))
            .await
            .unwrap_err();

        assert!(
            error.message.contains("Select some lines of code"),
            "{error:?}"
        );
        assert!(repo.list_tangents(&id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_range_that_holds_is_opened_as_a_tangent_of_its_thread() {
        let (repo, id) = thread().await;

        let tangent = create_code_tangent(&repo, code_request(&id, 1))
            .await
            .unwrap();

        assert_eq!(tangent.parent_conversation_id, id);
        assert_eq!(
            tangent.code.as_ref().map(|code| code.path.as_str()),
            Some("src/app.rs")
        );
        let listed = repo
            .list_code_tangents("/work/lattice", "src/app.rs")
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
    }

    #[tokio::test]
    async fn a_truncate_hands_back_an_answer_saved_before_references_with_its_references() {
        use crate::features::conversation::chat::ports::ChatStorage;
        use crate::features::conversation::chat::test_runtime::FakeRuntime;
        use lattice_core::application::contracts::replies::ReplyPieceDto;
        use lattice_core::domain::conversation::MessageRole;

        let runtime = FakeRuntime::default();
        let service = runtime.conversation_service();
        let id = service
            .create_conversation("Thread".to_owned(), None)
            .await
            .unwrap()
            .id
            .to_string();
        service
            .add_user_message(&id, "Why is the valley colder?".to_owned(), 0)
            .await
            .unwrap();
        let sources = serde_json::json!({ "sources": [{
            "documentId": "doc-weather", "chunkId": "doc-weather-chunk", "content": "Cold air sinks.",
            "score": 0.5, "fileName": "weather.txt", "filePath": "/notes/weather.txt",
            "mimeType": "text/plain", "category": "Text File", "fileSizeBytes": 10,
            "modifiedAt": "2025-01-01T00:00:00Z", "citationId": 1,
        }] });
        let answer = service
            .add_message_with_metadata(
                &id,
                MessageRole::Assistant,
                "Cold air sinks [1].".to_owned(),
                0,
                "completed".to_owned(),
                Some(sources.to_string()),
            )
            .await
            .unwrap();
        service
            .add_user_message(&id, "And at noon?".to_owned(), 0)
            .await
            .unwrap();

        let truncated = truncate_conversation_after_impl(
            TruncateConversationAfterRequestDto {
                conversation_id: id,
                message_id: answer.id.to_string(),
                inclusive: false,
            },
            &runtime,
        )
        .await
        .unwrap();

        assert_eq!(truncated.deleted_count, 1);
        let [question, answer] = truncated.messages.as_slice() else {
            panic!("two messages stay, got {}", truncated.messages.len());
        };
        assert_eq!(question.reply, None);
        let Some(
            [ReplyPieceDto::Text { text }, ReplyPieceDto::Reference { reference }, ReplyPieceDto::Text { text: end }],
        ) = answer.reply.as_deref()
        else {
            panic!("the answer's pieces: {:?}", answer.reply);
        };
        assert_eq!(text, "Cold air sinks ");
        assert_eq!(reference.kind, "source");
        assert_eq!(end, ".");
    }

    #[tokio::test]
    async fn a_question_the_failed_turn_already_saved_is_not_restored_twice() {
        let (repo, id) = thread().await;
        // What the chat turn leaves behind when generation fails.
        repo.add_message_with_status(
            &id,
            lattice_core::domain::conversation::MessageRole::User,
            "why?",
            0,
            None,
            "failed",
        )
        .await
        .unwrap();

        restore_lifted_question(&repo, &id, Some(0), "why?", None).await;

        assert_eq!(repo.get_messages(&id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_question_lost_before_the_turn_saved_it_is_put_back_failed() {
        let (repo, id) = thread().await;

        restore_lifted_question(&repo, &id, Some(0), "why?", None).await;

        let messages = repo.get_messages(&id).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "why?");
        assert_eq!(messages[0].status, "failed");
    }

    /// A question put back after a failed regenerate shows the restaged
    /// copies, which it then claims, and keeps the rest of its record.
    #[test]
    fn a_restored_question_names_the_restaged_pictures() {
        let copy = crate::features::conversation::chat::test_runtime::test_attachment(2, 64, 64);
        let metadata = with_pictures(
            Some(r#"{"requestId":"r-1","images":[{"id":"gone"}]}"#.into()),
            std::slice::from_ref(&copy),
        )
        .unwrap();
        let metadata: serde_json::Value = serde_json::from_str(&metadata).unwrap();
        assert_eq!(metadata["requestId"], "r-1");
        assert_eq!(metadata["images"][0]["id"], copy.id.as_str());
        assert_eq!(metadata["images"].as_array().unwrap().len(), 1);
        assert_eq!(with_pictures(Some("{}".into()), &[]), Some("{}".into()));
    }

    #[tokio::test]
    async fn restored_question_preserves_failure_reason_or_marks_cancelled_failed() {
        let (repo, id) = thread().await;
        let err_meta = with_outcome_metadata(
            Some(r#"{"requestId":"r-err","cancelled":true}"#.into()),
            false,
            Some("Backend timeout"),
        );
        restore_lifted_question(&repo, &id, Some(0), "retry me", err_meta.as_deref()).await;

        let cancel_meta =
            with_outcome_metadata(Some(r#"{"requestId":"r-stop"}"#.into()), true, None);
        restore_lifted_question(&repo, &id, Some(1), "stopped me", cancel_meta.as_deref()).await;

        let messages = repo.get_messages(&id).await.unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].status, "failed");
        let meta0: serde_json::Value =
            serde_json::from_str(messages[0].metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta0["requestId"], "r-err");
        assert_eq!(meta0["error"], "Backend timeout");
        assert!(meta0.get("cancelled").is_none());

        assert_eq!(messages[1].status, "failed");
        let meta1: serde_json::Value =
            serde_json::from_str(messages[1].metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta1["requestId"], "r-stop");
        assert_eq!(meta1["cancelled"], true);
        assert!(meta1.get("error").is_none());
    }
}
