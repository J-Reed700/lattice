//! Persistence for study guide tangents: seeded conversations branching from lesson text.

use super::*;
use crate::lessons::ready_lesson::ensure_accepted;
use async_trait::async_trait;
use lattice_core::application::ports::ConversationCopies;
use lattice_core::shared::error::{AppError, Result};
use std::sync::Arc;

#[derive(sqlx::FromRow)]
struct TangentRow {
    conversation_id: String,
    program_id: String,
    program_title: String,
    space_id: String,
    module_id: String,
    module_title: String,
    lesson_id: String,
    lesson_title: String,
    section_index: Option<i64>,
    section_title: Option<String>,
    selected_text: String,
    title: String,
    created_at: i64,
    updated_at: String,
    message_count: i64,
    context_message_count: i64,
}

impl From<TangentRow> for LearningTangentDto {
    fn from(row: TangentRow) -> Self {
        Self {
            conversation_id: row.conversation_id,
            program_id: row.program_id,
            program_title: row.program_title,
            space_id: row.space_id,
            module_id: row.module_id,
            module_title: row.module_title,
            lesson_id: row.lesson_id,
            lesson_title: row.lesson_title,
            section_index: row.section_index,
            section_title: row.section_title,
            selected_text: row.selected_text,
            title: row.title,
            created_at: row.created_at,
            updated_at: row.updated_at,
            message_count: row.message_count,
            context_message_count: row.context_message_count,
        }
    }
}

impl LearningRepository {
    /// Opens a tangent on a passage of an accepted course's lesson: a
    /// conversation in the course's space that opens with the quoted passage,
    /// registered with its lesson and section. Its course turn grounds it in the
    /// course's numbered passages, so the conversation starts with no document
    /// or web page linked, and no document joins the course's space.
    pub async fn create_tangent(
        &self,
        request: &CreateLearningTangentRequestDto,
    ) -> Result<LearningTangentDto> {
        let trimmed = request.selected_text.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Select at least 1 character for a tangent.".into(),
            ));
        }
        if trimmed.chars().count() > lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS {
            return Err(AppError::InvalidInput(
                "Selected passage exceeds the maximum IPC payload size.".into(),
            ));
        }

        let mut tx = self.db.begin_write().await?;

        #[derive(sqlx::FromRow)]
        struct ProgramRow {
            title: String,
            status: String,
        }

        let program = sqlx::query_as::<_, ProgramRow>(
            "SELECT title, status FROM learning_programs WHERE id = ?",
        )
        .bind(&request.program_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!("Learning program {} not found", request.program_id))
        })?;
        ensure_accepted(parse_status(&program.status)?, "starting a tangent")?;

        #[derive(sqlx::FromRow)]
        struct ModuleRow {
            title: String,
        }

        let module = sqlx::query_as::<_, ModuleRow>(
            "SELECT title FROM learning_modules WHERE id = ? AND program_id = ?",
        )
        .bind(&request.module_id)
        .bind(&request.program_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!("Learning module {} not found", request.module_id))
        })?;

        #[derive(sqlx::FromRow)]
        struct LessonRow {
            title: String,
        }

        let lesson = sqlx::query_as::<_, LessonRow>(
            "SELECT title FROM learning_lessons WHERE id = ? AND program_id = ? AND module_id = ?",
        )
        .bind(&request.lesson_id)
        .bind(&request.program_id)
        .bind(&request.module_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!("Learning lesson {} not found", request.lesson_id))
        })?;

        let section_title = if let Some(title) = request
            .section_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(title.to_string())
        } else if let Some(idx) = request.section_index {
            let block_title: Option<String> = sqlx::query_scalar(
                "SELECT title FROM learning_blocks WHERE lesson_id = ? AND ordinal = ?",
            )
            .bind(&request.lesson_id)
            .bind(idx)
            .fetch_optional(&mut *tx)
            .await?;
            block_title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let now_utc = chrono::Utc::now();
        let now_epoch = now_utc.timestamp();
        let now_iso = now_utc.to_rfc3339();

        let space_id = format!("space_learning_{}", request.program_id);
        let space_exists: bool =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversation_spaces WHERE id = ?")
                .bind(&space_id)
                .fetch_one(&mut *tx)
                .await?
                > 0;

        if !space_exists {
            let base_name = format!("Course · {}", program.title);
            let name_taken: bool = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM conversation_spaces WHERE LOWER(name) = LOWER(?)",
            )
            .bind(&base_name)
            .fetch_one(&mut *tx)
            .await?
                > 0;

            let space_name = if name_taken {
                let suffix: String = request.program_id.chars().take(6).collect();
                format!("Course · {} ({})", program.title, suffix)
            } else {
                base_name
            };

            let space_desc = format!("Study space for course \"{}\"", program.title);

            // No space prompt: a tangent's course turn supplies its instructions
            // and the course's facts, which a prompt written here would repeat
            // and let go stale as the course changes.
            sqlx::query(
                r#"
                INSERT OR IGNORE INTO conversation_spaces (
                    id, name, description, icon, accent_color,
                    tool_preferences_json, is_archived, sort_order, created_at, updated_at
                ) VALUES (?, ?, ?, 'graduation-cap', NULL, NULL, 0, 0, ?, ?)
                "#,
            )
            .bind(&space_id)
            .bind(&space_name)
            .bind(&space_desc)
            .bind(&now_iso)
            .bind(&now_iso)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query(
            r#"
            INSERT OR IGNORE INTO collaborator_profiles (
                id, display_name, email, avatar_url, created_at, updated_at
            ) VALUES ('member_local_owner', 'Local Owner', NULL, NULL, ?, ?)
            "#,
        )
        .bind(&now_iso)
        .bind(&now_iso)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT OR IGNORE INTO conversation_space_members (
                space_id, member_id, role, created_at, updated_at
            ) VALUES (?, 'member_local_owner', 'owner', ?, ?)
            "#,
        )
        .bind(&space_id)
        .bind(&now_iso)
        .bind(&now_iso)
        .execute(&mut *tx)
        .await?;

        let conversation_id = uuid::Uuid::new_v4().to_string();

        let collapsed_title = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = if collapsed_title.chars().count() > 80 {
            let mut prefix: String = collapsed_title.chars().take(79).collect();
            prefix.push('…');
            prefix
        } else {
            collapsed_title
        };

        // No system prompt: the tangent's course turn supplies its instructions,
        // and the selection travels in the seeded assistant message below.
        sqlx::query(
            r#"
            INSERT INTO conversations (
                id, title, space_id,
                created_at, updated_at, message_count, total_tokens,
                next_message_sequence,
                tangent_parent_id, tangent_selection, tangent_context_message_count
            ) VALUES (?, ?, ?, ?, ?, 1, 0, 2, NULL, ?, 1)
            "#,
        )
        .bind(&conversation_id)
        .bind(&title)
        .bind(&space_id)
        .bind(&now_iso)
        .bind(&now_iso)
        .bind(trimmed)
        .execute(&mut *tx)
        .await?;

        let message_id = uuid::Uuid::new_v4().to_string();
        let quoted_selection = trimmed
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let message_content = if let Some(sec) = &section_title {
            format!(
                "**[Course: {} · {} › {} ({})]**\n\n{}\n\n---\n*(Tangent started from study guide selection)*",
                program.title, module.title, lesson.title, sec, quoted_selection
            )
        } else {
            format!(
                "**[Course: {} · {} › {}]**\n\n{}\n\n---\n*(Tangent started from study guide selection)*",
                program.title, module.title, lesson.title, quoted_selection
            )
        };
        let content_digest = format!("sha256:{}", sha256_hex(&message_content));

        sqlx::query(
            r#"
            INSERT INTO conversation_messages (
                id, conversation_id, role, content, tokens, created_at, metadata, status, sequence, content_digest
            ) VALUES (?, ?, 'assistant', ?, 0, ?, NULL, 'completed', 1, ?)
            "#,
        )
        .bind(&message_id)
        .bind(&conversation_id)
        .bind(&message_content)
        .bind(&now_iso)
        .bind(&content_digest)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO learning_tangents (
                conversation_id, program_id, module_id, lesson_id,
                section_index, section_title, selected_text,
                context_message_count, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?)
            "#,
        )
        .bind(&conversation_id)
        .bind(&request.program_id)
        .bind(&request.module_id)
        .bind(&request.lesson_id)
        .bind(request.section_index)
        .bind(&section_title)
        .bind(trimmed)
        .bind(now_epoch)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        Ok(LearningTangentDto {
            conversation_id,
            program_id: request.program_id.clone(),
            program_title: program.title,
            space_id,
            module_id: request.module_id.clone(),
            module_title: module.title,
            lesson_id: request.lesson_id.clone(),
            lesson_title: lesson.title,
            section_index: request.section_index,
            section_title,
            selected_text: trimmed.to_string(),
            title,
            created_at: now_epoch,
            updated_at: now_iso,
            message_count: 1,
            context_message_count: 1,
        })
    }

    /// The course tangents a learner sees, most recently active first: every
    /// registered tangent of the course, or of every course when `program_id` is
    /// blank, except a side thread branched from a message of another chat. A
    /// side thread is listed under the chat it was branched from, as every side
    /// thread is, until it is promoted to a chat of its own.
    pub async fn list_tangents(&self, program_id: Option<&str>) -> Result<Vec<LearningTangentDto>> {
        let pid = program_id.map(str::trim).filter(|s| !s.is_empty());
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query_as::<_, TangentRow>(
            r#"
            SELECT
                lt.conversation_id,
                lt.program_id,
                p.title AS program_title,
                COALESCE(c.space_id, 'space_learning_' || lt.program_id) AS space_id,
                lt.module_id,
                m.title AS module_title,
                lt.lesson_id,
                l.title AS lesson_title,
                lt.section_index,
                lt.section_title,
                lt.selected_text,
                c.title,
                lt.created_at,
                c.updated_at,
                c.message_count,
                lt.context_message_count
            FROM learning_tangents lt
            INNER JOIN conversations c ON c.id = lt.conversation_id
            INNER JOIN learning_programs p ON p.id = lt.program_id
            INNER JOIN learning_modules m ON m.id = lt.module_id AND m.program_id = lt.program_id
            INNER JOIN learning_lessons l ON l.id = lt.lesson_id AND l.program_id = lt.program_id
            WHERE (? IS NULL OR lt.program_id = ?)
              AND c.tangent_parent_id IS NULL
            ORDER BY c.updated_at DESC, lt.created_at DESC
            "#,
        )
        .bind(pid)
        .bind(pid)
        .fetch_all(&mut *read)
        .await?;
        read.commit().await?;
        Ok(rows.into_iter().map(LearningTangentDto::from).collect())
    }
}

impl LearningRepository {
    /// What a copy of a conversation keeps of a tangent's registration.
    pub fn tangent_copies() -> Arc<dyn ConversationCopies> {
        Arc::new(TangentCopies)
    }
}

/// A copy of a course's tangent is a course tangent of the same section, however
/// it came about: a fork, a continuation, or a message tangent branched from
/// the tangent's conversation. It shows the passage its own conversation was
/// opened on, when that has one, else the tangent's. This is the one place that
/// says so.
struct TangentCopies;

#[async_trait]
impl ConversationCopies for TangentCopies {
    async fn keep(
        &self,
        tx: &mut WriteTx,
        source_id: &str,
        copy_id: &str,
        inherited_messages: u32,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO learning_tangents (
                conversation_id, program_id, module_id, lesson_id,
                section_index, section_title, selected_text,
                context_message_count, created_at
            )
            SELECT ?, lt.program_id, lt.module_id, lt.lesson_id,
                   lt.section_index, lt.section_title,
                   COALESCE(
                       (SELECT NULLIF(TRIM(c.tangent_selection), '') FROM conversations c WHERE c.id = ?),
                       lt.selected_text
                   ),
                   ?, ?
            FROM learning_tangents lt
            WHERE lt.conversation_id = ?
            "#,
        )
        .bind(copy_id)
        .bind(copy_id)
        .bind(i64::from(inherited_messages))
        .bind(chrono::Utc::now().timestamp())
        .bind(source_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod migration_harness;
#[cfg(test)]
mod prompt_migration_tests;
#[cfg(test)]
mod source_migration_tests;
#[cfg(test)]
mod tests;
