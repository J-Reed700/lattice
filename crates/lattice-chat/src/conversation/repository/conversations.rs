//! Conversation rows: create, read, list, update and delete.

use super::document_references::document_references_of;
use super::messages::messages_of;
use super::ConversationRepository;
use crate::conversation::repository::mapper::{
    ConversationModel, ConversationRowMapper, ConversationSummaryMapper, ConversationSummaryModel,
    ModelChoiceColumn,
};
use chrono::Utc;
use lattice_core::domain::conversation::{
    ChatModelChoice, CompactionRecord, Conversation, ConversationAggregate,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Page;
use lattice_core::shared::persistence::WriteTx;
use lattice_core::shared::types::ConversationId;
use lattice_store::file_intents::{record_releases_sql, run_id, FileStore};
use sqlx::{Row, SqliteConnection};
use std::collections::HashMap;

/// Sentinel conversation holding standalone `/search` and `/references` web snapshots.
/// Never exposed as a user chat thread in listings and never user-mutable/deletable.
pub(crate) const INTERNAL_LIBRARY_SNAPSHOTS_ID: &str = "__library_snapshots__";

/// Prefix for internal Memory Hub inbox conversations (`hub_inbox:{space_id}`).
/// Never exposed in listings/exports and never user-mutable/deletable.
pub(crate) const INTERNAL_HUB_INBOX_PREFIX: &str = "hub_inbox:";

/// Prefix for standalone manual Memory Workspace anchor conversations (`manual_memory:{space_id}`).
pub(crate) const INTERNAL_MANUAL_MEMORY_PREFIX: &str = "manual_memory:";

/// SQL `LIKE` pattern matching [`INTERNAL_HUB_INBOX_PREFIX`] with escaped `_`
/// (pair with `ESCAPE '\'`).
pub(crate) const INTERNAL_HUB_INBOX_LIKE: &str = r"hub\_inbox:%";

pub(crate) fn is_internal_conversation(id: &str) -> bool {
    id == INTERNAL_LIBRARY_SNAPSHOTS_ID
        || id.starts_with(INTERNAL_HUB_INBOX_PREFIX)
        || id.starts_with(INTERNAL_MANUAL_MEMORY_PREFIX)
}

pub(super) fn reject_internal_conversation(id: &str) -> Result<()> {
    if is_internal_conversation(id) {
        return Err(AppError::NotFound(format!("Conversation not found: {id}")));
    }
    Ok(())
}

impl ConversationRepository {
    /// Alias for `create_conversation`; the conversation follows the Settings
    /// default model.
    pub async fn create(&self, title: &str, system_prompt: Option<&str>) -> Result<Conversation> {
        self.create_conversation(title, system_prompt).await
    }

    /// Conversations, most recently updated first.
    pub async fn list(&self, limit: Option<i64>, offset: Option<i64>) -> Result<Vec<Conversation>> {
        self.find_all(limit, offset).await
    }

    /// Updates conversation metadata; `system_prompt` of `Some(None)` clears it.
    pub async fn update(
        &self,
        id: &str,
        title: Option<&str>,
        system_prompt: Option<Option<&str>>,
        _message_count: Option<i64>,
        _total_tokens: Option<i64>,
    ) -> Result<()> {
        reject_internal_conversation(id)?;
        if title.is_none() && system_prompt.is_none() {
            return Ok(());
        }
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        if let Some(new_title) = title {
            set_title(&mut tx, id, new_title).await?;
        }
        if let Some(new_system_prompt) = system_prompt {
            set_system_prompt(&mut tx, id, new_system_prompt).await?;
        }
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;
        Ok(())
    }

    /// The full aggregate, with messages and document references.
    pub async fn load_aggregate(&self, id: &str) -> Result<Option<ConversationAggregate>> {
        self.find_aggregate_by_id(id).await
    }
    pub async fn create_conversation(
        &self,
        title: &str,
        system_prompt: Option<&str>,
    ) -> Result<Conversation> {
        let id = ConversationId::new();
        let now = Utc::now().to_rfc3339();

        // Store value to avoid E0716 temporary value dropped error
        let id_str = id.to_string();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO conversations (id, title, system_prompt, created_at, updated_at, message_count, total_tokens)
            VALUES (?, ?, ?, ?, ?, 0, 0)
            "#,
        )
        .bind(&id_str)
        .bind(title)
        .bind(system_prompt)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create conversation: {}", e)))?;
        tx.commit().await?;

        Ok(Conversation {
            id,
            title: title.to_string(),
            model_choice: ChatModelChoice::Default,
            system_prompt: system_prompt.map(|s| s.to_string()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            message_count: 0,
            total_tokens: 0,
        })
    }

    pub async fn find_by_id(&self, id: &str) -> Result<Option<Conversation>> {
        if is_internal_conversation(id) {
            return Ok(None);
        }
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| AppError::Database(format!("Failed to find conversation: {}", e)))?;
        let found = find_conversation(&mut read, id).await?;
        read.commit().await?;
        Ok(found)
    }

    pub async fn find_aggregate_by_id(&self, id: &str) -> Result<Option<ConversationAggregate>> {
        if is_internal_conversation(id) {
            return Ok(None);
        }
        let mut tx = self
            .db
            .begin_read()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        let Some(conversation) = find_conversation(&mut tx, id).await? else {
            return Ok(None);
        };
        let messages = messages_of(&mut tx, id).await?;
        let document_refs = document_references_of(&mut tx, id).await?;
        let compaction = load_summary(&mut tx, id).await?;
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(Some(ConversationAggregate::from_persistence(
            conversation,
            messages,
            document_refs,
            compaction,
        )))
    }

    /// Load the compaction summary for a conversation, if any. At most one row
    /// can exist per conversation: `conversation_summaries.conversation_id` is
    /// UNIQUE and the memory commit conflicts on it, so a re-compaction updates
    /// the row in place and a read never has to choose between two.
    pub async fn get_summary(&self, id: &str) -> Result<Option<CompactionRecord>> {
        let mut read = self.db.begin_read().await.map_err(|e| {
            AppError::Database(format!("Failed to load conversation summary: {}", e))
        })?;
        let summary = load_summary(&mut read, id).await?;
        read.commit().await?;
        Ok(summary)
    }

    pub async fn find_all(
        &self,
        limit: Option<i64>,
        offset: Option<i64>,
    ) -> Result<Vec<Conversation>> {
        let page = Page::new(limit, offset)?;

        let mut read = self.db.begin_read().await?;
        let db_models = sqlx::query_as::<_, ConversationModel>(
            r#"
            SELECT id, title, model_choice, system_prompt, created_at, updated_at,
                   message_count, total_tokens
            FROM conversations
            WHERE tangent_parent_id IS NULL
              AND COALESCE(is_system_ledger, 0) = 0
              AND id != ?
              AND id NOT LIKE ? ESCAPE '\'
            ORDER BY updated_at DESC
            LIMIT ? OFFSET ?
            "#,
        )
        .bind(INTERNAL_LIBRARY_SNAPSHOTS_ID)
        .bind(INTERNAL_HUB_INBOX_LIKE)
        .bind(page.sql_limit())
        .bind(page.offset())
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to list conversations: {}", e)))?;
        read.commit().await?;

        Ok(ConversationRowMapper::to_entities(&db_models))
    }

    pub async fn update_title(&self, id: &str, new_title: &str) -> Result<()> {
        reject_internal_conversation(id)?;
        let mut tx = self.db.begin_write().await.map_err(|e| {
            AppError::Database(format!("Failed to update conversation title: {}", e))
        })?;
        set_title(&mut tx, id, new_title).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn update_system_prompt(&self, id: &str, system_prompt: Option<&str>) -> Result<()> {
        reject_internal_conversation(id)?;
        let mut tx = self.db.begin_write().await.map_err(|e| {
            AppError::Database(format!(
                "Failed to update conversation system prompt: {}",
                e
            ))
        })?;
        set_system_prompt(&mut tx, id, system_prompt).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The model this chat asked for.
    pub async fn model_choice(&self, conversation_id: &str) -> Result<ChatModelChoice> {
        let mut read = self.db.begin_read().await?;
        let column: Option<String> =
            sqlx::query_scalar("SELECT model_choice FROM conversations WHERE id = ?")
                .bind(conversation_id)
                .fetch_optional(&mut *read)
                .await
                .map_err(|e| AppError::Database(format!("Failed to read model choice: {}", e)))?
                .ok_or_else(|| {
                    AppError::NotFound(format!("Conversation not found: {}", conversation_id))
                })?;
        read.commit().await?;
        ChatModelChoice::from_column(conversation_id, column.as_deref())
    }

    /// Records the model this chat asks for. Settings and every other chat are
    /// untouched; a turn already running keeps the model it pinned.
    pub async fn set_model_choice(
        &self,
        conversation_id: &str,
        choice: &ChatModelChoice,
    ) -> Result<()> {
        reject_internal_conversation(conversation_id)?;
        let column = ModelChoiceColumn::to_column(choice)?;
        let mut tx = self.db.begin_write().await?;
        let result =
            sqlx::query("UPDATE conversations SET model_choice = ?, updated_at = ? WHERE id = ?")
                .bind(column)
                .bind(Utc::now().to_rfc3339())
                .bind(conversation_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| AppError::Database(format!("Failed to set model choice: {}", e)))?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Conversation not found: {}",
                conversation_id
            )));
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        reject_internal_conversation(id)?;
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;

        // The files of what goes with the conversation and, by cascade, its
        // tangents and theirs, recorded in the same transaction as let go of:
        // the sweeps delete only what such a record names. The chat's own
        // attachments are deleted before this through the document use case;
        // any left, and its tangents', are recorded for the startup sweep.
        const SUBTREE: &str = "(WITH RECURSIVE subtree(id) AS (SELECT ? UNION \
             SELECT c.id FROM conversations c JOIN subtree s ON c.tangent_parent_id = s.id) \
             SELECT id FROM subtree)";
        for (store, name, table, column) in [
            (
                FileStore::WebSnapshot,
                "id",
                "web_page_snapshots",
                "conversation_id",
            ),
            (
                FileStore::ChatImage,
                "id || '.' || ext",
                "chat_images",
                "conversation_id",
            ),
            (
                FileStore::Attachment,
                "id",
                "documents",
                "owner_conversation_id",
            ),
        ] {
            let from = format!("{table} WHERE {column} IN {SUBTREE}");
            sqlx::query(sqlx::AssertSqlSafe(record_releases_sql(store, name, &from)))
                .bind(run_id())
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    AppError::Database(format!("Failed to record released files: {}", e))
                })?;
        }

        let result = sqlx::query("DELETE FROM conversations WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to delete conversation: {}", e)))?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Conversation not found: {}",
                id
            )));
        }

        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(())
    }
    pub async fn save_aggregate(&self, aggregate: &ConversationAggregate) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let conversation = aggregate.conversation();

        // Store value to avoid E0716 temporary value dropped error
        let id_str = conversation.id.to_string();
        reject_internal_conversation(&id_str)?;

        let mut tx = self.db.begin_write().await?;
        let result = sqlx::query(
            r#"
            UPDATE conversations
            SET title = ?,
                system_prompt = ?,
                message_count = ?,
                total_tokens = ?,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&conversation.title)
        .bind(&conversation.system_prompt)
        .bind(conversation.message_count)
        .bind(conversation.total_tokens)
        .bind(&now)
        .bind(&id_str)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to save aggregate: {}", e)))?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Conversation not found: {}",
                conversation.id
            )));
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn count(&self) -> Result<usize> {
        let mut read = self.db.begin_read().await?;
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM conversations WHERE tangent_parent_id IS NULL AND COALESCE(is_system_ledger, 0) = 0 AND id != ? AND id NOT LIKE ? ESCAPE '\\'",
        )
        .bind(INTERNAL_LIBRARY_SNAPSHOTS_ID)
        .bind(INTERNAL_HUB_INBOX_LIKE)
        .fetch_one(&mut *read)
        .await
        .map(|c| c as usize)
        .map_err(|e| AppError::Database(format!("Failed to count conversations: {}", e)))?;
        read.commit().await?;
        Ok(count)
    }

    pub async fn exists(&self, id: &str) -> Result<bool> {
        if is_internal_conversation(id) {
            return Ok(false);
        }
        let mut read = self.db.begin_read().await?;
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ? AND COALESCE(is_system_ledger, 0) = 0 AND id != ? AND id NOT LIKE ? ESCAPE '\\')",
        )
        .bind(id)
        .bind(INTERNAL_LIBRARY_SNAPSHOTS_ID)
        .bind(INTERNAL_HUB_INBOX_LIKE)
        .fetch_one(&mut *read)
        .await
        .map_err(|e| {
            AppError::Database(format!("Failed to check conversation existence: {}", e))
        })?;
        read.commit().await?;
        Ok(exists)
    }

    /// The titles of the conversations `ids` name, keyed by id.
    pub async fn titles_of(&self, ids: &[&str]) -> Result<HashMap<String, String>> {
        let ids = serde_json::to_string(ids).map_err(|e| AppError::Serialization(e.to_string()))?;
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query(
            "SELECT id, title FROM conversations WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(ids)
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(e.to_string()))?;
        read.commit().await?;
        Ok(rows
            .iter()
            .map(|row| (row.get::<String, _>("id"), row.get::<String, _>("title")))
            .collect())
    }
}

async fn find_conversation(
    connection: &mut SqliteConnection,
    id: &str,
) -> Result<Option<Conversation>> {
    let db_model = sqlx::query_as::<_, ConversationModel>(
        r#"
            SELECT id, title, model_choice, system_prompt, created_at, updated_at,
                   message_count, total_tokens
            FROM conversations
            WHERE id = ? AND COALESCE(is_system_ledger, 0) = 0 AND id != ? AND id NOT LIKE ? ESCAPE '\'
            "#,
    )
    .bind(id)
    .bind(INTERNAL_LIBRARY_SNAPSHOTS_ID)
    .bind(INTERNAL_HUB_INBOX_LIKE)
    .fetch_optional(connection)
    .await
    .map_err(|e| AppError::Database(format!("Failed to find conversation: {}", e)))?;

    match db_model {
        Some(model) => Ok(Some(ConversationRowMapper::to_entity(&model)?)),
        None => Ok(None),
    }
}

async fn load_summary(
    connection: &mut SqliteConnection,
    id: &str,
) -> Result<Option<CompactionRecord>> {
    let model = sqlx::query_as::<_, ConversationSummaryModel>(
        r#"
            SELECT id, conversation_id, summary_text, up_to_message_id,
                   original_message_count, original_tokens, summary_tokens,
                   compression_ratio, created_at
            FROM conversation_summaries
            WHERE conversation_id = ?
            "#,
    )
    .bind(id)
    .fetch_optional(connection)
    .await
    .map_err(|e| AppError::Database(format!("Failed to load conversation summary: {}", e)))?;

    match model {
        Some(m) => Ok(Some(ConversationSummaryMapper::to_entity(&m)?)),
        None => Ok(None),
    }
}

async fn set_title(tx: &mut WriteTx, id: &str, new_title: &str) -> Result<()> {
    let now = Utc::now().to_rfc3339();

    let result = sqlx::query(
        r#"
            UPDATE conversations
            SET title = ?, updated_at = ?
            WHERE id = ?
            "#,
    )
    .bind(new_title)
    .bind(&now)
    .bind(id)
    .execute(&mut **tx)
    .await
    .map_err(|e| AppError::Database(format!("Failed to update conversation title: {}", e)))?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Conversation not found: {}",
            id
        )));
    }

    Ok(())
}

async fn set_system_prompt(tx: &mut WriteTx, id: &str, system_prompt: Option<&str>) -> Result<()> {
    let now = Utc::now().to_rfc3339();

    let result = sqlx::query(
        r#"
            UPDATE conversations
            SET system_prompt = ?, updated_at = ?
            WHERE id = ?
            "#,
    )
    .bind(system_prompt)
    .bind(&now)
    .bind(id)
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        AppError::Database(format!(
            "Failed to update conversation system prompt: {}",
            e
        ))
    })?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(format!(
            "Conversation not found: {}",
            id
        )));
    }

    Ok(())
}
