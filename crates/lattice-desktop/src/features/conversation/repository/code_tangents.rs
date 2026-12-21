//! Tangents whose source is a range of code.
//!
//! A code tangent is a conversation like any other tangent: it hangs from a
//! parent thread, sits out of the conversation lists, leaves with its parent and
//! can be made a conversation. What makes it about code is its row in
//! `code_tangents`, and the first message of its transcript, which quotes the
//! lines. That message is inherited context, as the answer a tangent of a reply
//! copies is, so the tangent's own discussion starts after it.

use super::fork::token_estimate;
use super::tangents::{ConversationTangentRow, TANGENT_SELECT};
use super::ConversationRepository;
use crate::features::conversation::code_tangent::CodeAnchor;
use crate::features::conversation::tangent_dto::{CodeTangentSummaryDto, ConversationTangentDto};
use chrono::Utc;
use lattice_core::application::contracts::explorer::{ExplorerFocusDto, ExplorerLineRangeDto};
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::shared::error::{AppError, Result};

impl ConversationRepository {
    /// Opens a side thread about `anchor`, hanging from `parent_id`.
    ///
    /// The tangent reads the repository's folder, as an Explorer thread does,
    /// so the model can open the rest of the code (the thread must read that
    /// same folder); it is not bound to a review,
    /// which would add the review's tools to a question about some lines. A
    /// parent that is itself a tangent passes the new one up to the thread that
    /// holds it, as a tangent of a reply does. Parent, tangent, quotation and
    /// anchor are written together or not at all.
    pub async fn create_code_tangent(
        &self,
        parent_id: &str,
        anchor: &CodeAnchor,
    ) -> Result<ConversationTangentDto> {
        super::conversations::reject_internal_conversation(parent_id)?;
        #[derive(sqlx::FromRow)]
        struct ParentRow {
            space_id: String,
            model_choice: Option<String>,
            system_prompt: Option<String>,
            tangent_parent_id: Option<String>,
            explorer_root: Option<String>,
        }

        let mut tx = self.db.begin_write().await?;
        let parent = sqlx::query_as::<_, ParentRow>(
            "SELECT space_id, model_choice, system_prompt, tangent_parent_id, explorer_root
             FROM conversations WHERE id = ?",
        )
        .bind(parent_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to load the thread to branch: {e}")))?
        .ok_or_else(|| AppError::NotFound(format!("Conversation {parent_id} not found")))?;
        // The tangent reads the folder its thread reads, and no other: lines
        // from somewhere else would widen what the model may open. Paths are
        // compared by their parts, so `/work/app/` is the folder `/work/app`;
        // what is stored is the thread's own spelling of it, because every list
        // finds a tangent by that exact text.
        let Some(root) = parent
            .explorer_root
            .as_deref()
            .filter(|bound| std::path::Path::new(bound) == std::path::Path::new(anchor.root()))
        else {
            return Err(AppError::InvalidInput(
                "Those lines aren't in the folder this thread reads.".to_owned(),
            ));
        };
        let holder = parent.tangent_parent_id.as_deref().unwrap_or(parent_id);

        let id = uuid::Uuid::new_v4().to_string();
        let quotation = anchor.quotation();
        let tokens = token_estimate(&quotation);
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO conversations
                (id, title, model_choice, system_prompt, space_id, explorer_root,
                 created_at, updated_at, message_count, total_tokens,
                 tangent_parent_id, tangent_selection, tangent_context_message_count)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, 1)
            "#,
        )
        .bind(&id)
        .bind(anchor.title())
        .bind(&parent.model_choice)
        .bind(&parent.system_prompt)
        .bind(&parent.space_id)
        .bind(root)
        .bind(&now)
        .bind(&now)
        .bind(tokens)
        .bind(holder)
        .bind(anchor.excerpt())
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create the tangent: {e}")))?;

        let sequence = Self::allocate_sequence(&mut tx, &id).await?;
        sqlx::query(
            r#"
            INSERT INTO conversation_messages
                (id, conversation_id, role, content, tokens, created_at, metadata, status,
                 sequence, content_digest)
            VALUES (?, ?, 'assistant', ?, ?, ?, NULL, 'completed', ?, ?)
            "#,
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&id)
        .bind(&quotation)
        .bind(tokens)
        .bind(&now)
        .bind(sequence)
        .bind(compute_digest(&quotation))
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to quote the code: {e}")))?;

        sqlx::query(
            r#"
            INSERT INTO code_tangents
                (conversation_id, root, path, start_line, line_count, revision, excerpt,
                 surface, review_id)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(root)
        .bind(anchor.path())
        .bind(i64::from(anchor.start_line()))
        .bind(i64::from(anchor.line_count()))
        .bind(anchor.revision())
        .bind(anchor.excerpt())
        .bind(anchor.surface().as_str())
        .bind(anchor.review_id())
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to record the code: {e}")))?;

        let tangent = sqlx::query_as::<_, ConversationTangentRow>(sqlx::AssertSqlSafe(format!(
            "{TANGENT_SELECT} WHERE c.id = ?"
        )))
        .bind(&id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to read the tangent: {e}")))?
        .into_dto()?;
        tx.commit().await?;
        Ok(tangent)
    }

    /// The tangents on one file of a repository, in file order, for the marks
    /// in its gutter and the cards under its lines. A tangent made a
    /// conversation has left the code and is not listed.
    pub async fn list_code_tangents(
        &self,
        root: &str,
        path: &str,
    ) -> Result<Vec<ConversationTangentDto>> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query_as::<_, ConversationTangentRow>(sqlx::AssertSqlSafe(format!(
            "{TANGENT_SELECT}
             WHERE t.root = ? AND t.path = ? AND c.tangent_parent_id IS NOT NULL
             ORDER BY t.start_line, c.created_at, c.id"
        )))
        .bind(root)
        .bind(path)
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to list the tangents on a file: {e}")))?;
        read.commit().await?;
        rows.into_iter()
            .map(ConversationTangentRow::into_dto)
            .collect()
    }

    /// How many tangents each version of each file of a repository has, for the
    /// counts beside a list of files: one read for the whole list, where asking
    /// each file for its tangents would read every quoted excerpt. Listed as
    /// `list_code_tangents` lists, so a tangent made a conversation is not counted.
    pub async fn code_tangent_summaries(&self, root: &str) -> Result<Vec<CodeTangentSummaryDto>> {
        #[derive(sqlx::FromRow)]
        struct SummaryRow {
            path: String,
            revision: Option<String>,
            tangents: i64,
        }

        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query_as::<_, SummaryRow>(
            "SELECT t.path, t.revision, COUNT(*) AS tangents
             FROM code_tangents t JOIN conversations c ON c.id = t.conversation_id
             WHERE t.root = ? AND c.tangent_parent_id IS NOT NULL
             GROUP BY t.path, t.revision
             ORDER BY t.path, t.revision",
        )
        .bind(root)
        .fetch_all(&mut *read)
        .await
        .map_err(|e| {
            AppError::Database(format!("Failed to count the tangents on a folder: {e}"))
        })?;
        read.commit().await?;
        Ok(rows
            .into_iter()
            .map(|row| CodeTangentSummaryDto {
                path: row.path,
                revision: row.revision,
                count: u32::try_from(row.tangents).unwrap_or(u32::MAX),
            })
            .collect())
    }

    /// What a turn of this conversation is told the user is looking at, when it
    /// is a tangent on code; `None` for every other conversation, a tangent made
    /// a conversation included.
    ///
    /// A tangent on the working tree names its file and lines, so the turn
    /// shows the model the file as the folder holds it and answers can point at
    /// its lines. A tangent on a commit names nothing: the folder may hold other
    /// code at those lines, and the quoted lines already open its transcript.
    /// Either way this replaces what the screen reports, since the file open in
    /// Explorer is not what the tangent is about.
    pub async fn code_tangent_focus(
        &self,
        conversation_id: &str,
    ) -> Result<Option<ExplorerFocusDto>> {
        #[derive(sqlx::FromRow)]
        struct FocusRow {
            path: String,
            start_line: i64,
            line_count: i64,
            revision: Option<String>,
        }

        let mut read = self.db.begin_read().await?;
        // Only while it is a tangent: one made a conversation has left the
        // code, and its turns follow the screen again.
        let row = sqlx::query_as::<_, FocusRow>(
            "SELECT t.path, t.start_line, t.line_count, t.revision
             FROM code_tangents t JOIN conversations c ON c.id = t.conversation_id
             WHERE t.conversation_id = ? AND c.tangent_parent_id IS NOT NULL",
        )
        .bind(conversation_id)
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to read a tangent's code: {e}")))?;
        read.commit().await?;
        Ok(row.map(|row| {
            if row.revision.is_some() {
                return ExplorerFocusDto::default();
            }
            let start_line = u32::try_from(row.start_line).unwrap_or(u32::MAX);
            let lines = u32::try_from(row.line_count).unwrap_or(u32::MAX);
            ExplorerFocusDto {
                open_path: Some(row.path),
                selection: Some(ExplorerLineRangeDto {
                    start_line,
                    end_line: start_line.saturating_add(lines.saturating_sub(1)),
                }),
            }
        }))
    }
}
