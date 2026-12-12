use super::branching_port::BranchRepository;
use super::ConversationRepository;
use crate::features::conversation::code_tangent::CodeSurface;
use crate::features::conversation::tangent_dto::{
    CodeAnchorDto, ConversationTangentDto, CreateTangentRequestDto,
};
use lattice_core::shared::error::{AppError, Result};

/// What a tangent is listed by, of either kind. A code tangent has a row in
/// `code_tangents`; a tangent of a message has none, so its `code_*` columns
/// are null. A tangent's own answers are the completed assistant messages after
/// the ones it inherited.
pub(super) const TANGENT_SELECT: &str = "SELECT c.id AS conversation_id,
    c.tangent_parent_id AS parent_conversation_id,
    COALESCE(c.forked_from_conversation_id, c.tangent_parent_id) AS source_conversation_id,
    c.forked_from_message_id AS source_message_id,
    c.tangent_selection AS selected_text, c.title, c.created_at, c.updated_at,
    c.tangent_context_message_count AS context_message_count,
    (SELECT COUNT(*) FROM conversation_messages m
      WHERE m.conversation_id = c.id AND m.role = 'assistant' AND m.status = 'completed'
        AND m.sequence > c.tangent_context_message_count) AS reply_count,
    t.root AS code_root, t.path AS code_path, t.start_line AS code_start_line,
    t.line_count AS code_line_count, t.revision AS code_revision, t.excerpt AS code_excerpt,
    t.surface AS code_surface, t.review_id AS code_review_id
    FROM conversations c
    LEFT JOIN code_tangents t ON t.conversation_id = c.id";

#[derive(sqlx::FromRow)]
pub(super) struct ConversationTangentRow {
    conversation_id: String,
    parent_conversation_id: String,
    source_conversation_id: String,
    source_message_id: Option<String>,
    selected_text: String,
    title: String,
    created_at: String,
    updated_at: String,
    context_message_count: i64,
    reply_count: i64,
    code_root: Option<String>,
    code_path: Option<String>,
    code_start_line: Option<i64>,
    code_line_count: Option<i64>,
    code_revision: Option<String>,
    code_excerpt: Option<String>,
    code_surface: Option<String>,
    code_review_id: Option<String>,
}

impl ConversationTangentRow {
    /// The anchor a code tangent's row carries; `None` for a tangent of a
    /// message. Read as stored: the rules were checked when it was written.
    fn code(&self) -> Result<Option<CodeAnchorDto>> {
        let (
            Some(root),
            Some(path),
            Some(start_line),
            Some(line_count),
            Some(excerpt),
            Some(surface),
        ) = (
            &self.code_root,
            &self.code_path,
            self.code_start_line,
            self.code_line_count,
            &self.code_excerpt,
            &self.code_surface,
        )
        else {
            return Ok(None);
        };
        let surface = CodeSurface::parse(surface).ok_or_else(|| {
            AppError::Database(format!("Tangent has an unknown surface {surface:?}"))
        })?;
        Ok(Some(CodeAnchorDto {
            root: root.clone(),
            path: path.clone(),
            start_line: u32::try_from(start_line).unwrap_or(u32::MAX),
            line_count: u32::try_from(line_count).unwrap_or(u32::MAX),
            revision: self.code_revision.clone(),
            excerpt: excerpt.clone(),
            surface: surface.into(),
            review_id: self.code_review_id.clone(),
        }))
    }

    pub(super) fn into_dto(self) -> Result<ConversationTangentDto> {
        let code = self.code()?;
        Ok(ConversationTangentDto {
            conversation_id: self.conversation_id,
            parent_conversation_id: self.parent_conversation_id,
            source_conversation_id: self.source_conversation_id,
            source_message_id: self.source_message_id,
            selected_text: self.selected_text,
            title: self.title,
            created_at: self.created_at,
            updated_at: self.updated_at,
            context_message_count: self.context_message_count,
            reply_count: u32::try_from(self.reply_count).unwrap_or(0),
            code,
        })
    }
}

impl BranchRepository {
    pub async fn create_tangent(
        &self,
        request: CreateTangentRequestDto,
    ) -> Result<ConversationTangentDto> {
        let selected_text = request.selected_text.trim();
        if selected_text.is_empty() {
            return Err(AppError::InvalidInput(
                "Select some text for a tangent.".into(),
            ));
        }
        let title: String = selected_text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        let id = uuid::Uuid::new_v4().to_string();
        self.fork_with_tangent(
            &request.conversation_id,
            Some(&request.message_id),
            &id,
            &title,
            Some(selected_text),
        )
        .await?;
        let mut read = self.repository.db.begin_read().await?;
        let tangent = sqlx::query_as::<_, ConversationTangentRow>(sqlx::AssertSqlSafe(format!(
            "{TANGENT_SELECT} WHERE c.id = ?"
        )))
        .bind(&id)
        .fetch_one(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to read tangent: {e}")))?
        .into_dto()?;
        read.commit().await?;
        Ok(tangent)
    }
}

impl ConversationRepository {
    pub async fn list_tangents(&self, parent_id: &str) -> Result<Vec<ConversationTangentDto>> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query_as::<_, ConversationTangentRow>(sqlx::AssertSqlSafe(format!(
            "{TANGENT_SELECT} WHERE c.tangent_parent_id = ? ORDER BY c.updated_at DESC, c.id"
        )))
        .bind(parent_id)
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to list tangents: {e}")))?;
        read.commit().await?;
        rows.into_iter()
            .map(ConversationTangentRow::into_dto)
            .collect()
    }

    /// Promotion keeps the same id and transcript, including the fork context.
    /// Repeating it is harmless; an ordinary conversation remains ordinary.
    pub async fn promote_tangent(&self, id: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let result = sqlx::query("UPDATE conversations SET tangent_parent_id = NULL WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to promote tangent: {e}")))?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("Tangent {id} not found")));
        }
        tx.commit().await?;
        Ok(())
    }
}
