//! Which course a conversation teaches from, and as what. A tutor chat is bound
//! by `conversations.program_id` and `conversations.lesson_id`, written when the
//! chat is made; a course's tangent by its `learning_tangents` row alone, or,
//! branched as a side thread from a tutor chat's message, by the columns it
//! keeps from that chat.

use super::repository;
use crate::repository::require_accepted_course;
use lattice_core::domain::conversation::ConversationAggregate;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use serde::{Deserialize, Serialize};

/// A tutor chat to make: the course it teaches from, the lesson it is opened
/// from when it is, and its title.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CreateTutorChatRequestDto {
    pub program_id: String,
    /// The lesson the chat is opened from, when it is.
    pub lesson_id: Option<String>,
    pub title: String,
}

/// The part a conversation plays for the course it is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CourseRole {
    /// The course's own session, listed in its Tutor tab.
    Tutor,
    /// A side chat of the course: branched from a lesson passage, or from a
    /// message of a tutor chat.
    Tangent,
}

/// The course a conversation is bound to, and its part there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CourseBinding {
    pub program_id: String,
    pub lesson_id: Option<String>,
    pub role: CourseRole,
}

/// Makes a tutor chat of an accepted course, on one of its lessons when it is
/// opened from one, and returns the new conversation's id. The title follows
/// the conversation's own rule. The chat is written already bound, in the
/// transaction that checks the course and the lesson: no other writer changes
/// the course between the check and the write, and a refused chat leaves no
/// conversation behind.
pub async fn create_tutor_chat(
    database: &Database,
    request: &CreateTutorChatRequestDto,
) -> Result<String> {
    let chat = ConversationAggregate::new(request.title.clone(), None)?;
    let mut tx = database.begin_write().await?;
    require_accepted_course(&mut tx, &request.program_id, "opening its tutor").await?;
    if let Some(lesson_id) = &request.lesson_id {
        if !repository::lesson_in_program(&mut tx, lesson_id, &request.program_id).await? {
            return Err(AppError::NotFound(
                "Lesson does not belong to this learning program.".into(),
            ));
        }
    }
    repository::insert_tutor_chat(
        &mut tx,
        chat.conversation(),
        &request.program_id,
        request.lesson_id.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(chat.id().as_str().to_owned())
}
