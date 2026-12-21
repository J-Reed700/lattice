//! Branching a conversation into a sibling thread.

use super::branching_port::BranchRepository;
use super::ConversationRepository;
use chrono::Utc;
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::WriteTx;

/// What a continuation holds when it opens: the summary standing in for the
/// thread it carries on from.
const SUMMARY_MESSAGES: u32 = 1;

/// How a branch relates to the conversation it was copied from.
pub(super) enum BranchMode<'a> {
    /// Ordinary sibling branch (`fork`).
    Fork,
    /// New side thread attached to its parent (or root parent) on `selection`.
    Tangent { selection: &'a str },
    /// Standalone top-level deep copy of an existing tangent, leaving the
    /// tangent itself untouched on its parent thread.
    PromoteCopy,
}

impl BranchRepository {
    /// Creates a sibling conversation in the same space and copies messages up to
    /// and including `up_to_message_id` (all when `None`) with fresh ids and a
    /// fresh sequence run, plus `conversation_documents` and
    /// `conversation_web_sources`. Summaries, memory vectors and the memory ledger
    /// are not copied: their message ids would let the parent's later corrections
    /// leak into the branch. What other features keep for the conversation is
    /// copied by the `ConversationCopies` this is built with, in the same
    /// transaction. An `up_to_message_id` not in the conversation copies zero
    /// messages. Returns `(new conversation id, copied message count)`.
    pub async fn fork(
        &self,
        conversation_id: &str,
        up_to_message_id: Option<&str>,
        new_id: &str,
        new_title: &str,
    ) -> Result<(String, u32)> {
        self.branch_conversation(
            conversation_id,
            up_to_message_id,
            new_id,
            Some(new_title),
            BranchMode::Fork,
        )
        .await
    }

    /// Commits a branched conversation's transcript, sources and ownership
    /// together. A tangent must never briefly appear as a top-level chat.
    pub(super) async fn branch_conversation(
        &self,
        conversation_id: &str,
        up_to_message_id: Option<&str>,
        new_id: &str,
        new_title: Option<&str>,
        mode: BranchMode<'_>,
    ) -> Result<(String, u32)> {
        super::conversations::reject_internal_conversation(conversation_id)?;
        let mut tx = self
            .repository
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin fork: {}", e)))?;

        #[derive(sqlx::FromRow)]
        struct SourceConversationRow {
            title: String,
            model_choice: Option<String>,
            system_prompt: Option<String>,
            space_id: String,
            explorer_root: Option<String>,
            review_id: Option<String>,
            program_id: Option<String>,
            lesson_id: Option<String>,
            tangent_parent_id: Option<String>,
            tangent_selection: Option<String>,
            tangent_context_message_count: i64,
            is_code_tangent: bool,
        }

        let source = sqlx::query_as::<_, SourceConversationRow>(
            r#"
            SELECT c.title, c.model_choice, c.system_prompt, c.space_id, c.explorer_root,
                   c.review_id, c.program_id, c.lesson_id, c.tangent_parent_id,
                   c.tangent_selection, c.tangent_context_message_count,
                   (t.conversation_id IS NOT NULL) AS is_code_tangent
            FROM conversations c
            LEFT JOIN code_tangents t ON t.conversation_id = c.id
            WHERE c.id = ?
            "#,
        )
        .bind(conversation_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to load conversation to fork: {}", e)))?
        .ok_or_else(|| AppError::NotFound(format!("Conversation {} not found", conversation_id)))?;

        #[derive(sqlx::FromRow)]
        struct CopyRow {
            role: String,
            content: String,
            tokens: i64,
            created_at: String,
            metadata: Option<String>,
            status: String,
        }

        // Resolved before the branch row is written, because the anchor is also
        // the lineage link: an id that does not belong to the parent copies no
        // messages, and recording it would point the "branched from" line at a
        // turn that is not there.
        let anchor = match up_to_message_id {
            Some(anchor_id) => {
                ConversationRepository::load_message_position(&mut tx, conversation_id, anchor_id)
                    .await?
            }
            None => None,
        };
        let forked_from_message_id = anchor.as_ref().and(up_to_message_id);

        let mut rows: Vec<CopyRow> = match up_to_message_id {
            Some(_) => match &anchor {
                Some(anchor) => sqlx::query_as::<_, CopyRow>(
                    r#"
                        SELECT role, content, tokens, created_at, metadata, status
                        FROM conversation_messages
                        WHERE conversation_id = ?
                          AND (created_at < ? OR (created_at = ? AND rowid <= ?))
                        ORDER BY sequence ASC, created_at ASC, rowid ASC
                        "#,
                )
                .bind(conversation_id)
                .bind(&anchor.created_at)
                .bind(&anchor.created_at)
                .bind(anchor.rowid)
                .fetch_all(&mut *tx)
                .await
                .map_err(|e| {
                    AppError::Database(format!("Failed to read messages to copy: {}", e))
                })?,
                // Unknown anchor: copy nothing rather than everything.
                None => Vec::new(),
            },
            None => sqlx::query_as::<_, CopyRow>(
                r#"
                SELECT role, content, tokens, created_at, metadata, status
                FROM conversation_messages
                WHERE conversation_id = ?
                ORDER BY sequence ASC, created_at ASC, rowid ASC
                "#,
            )
            .bind(conversation_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to read messages to copy: {}", e)))?,
        };

        if let BranchMode::Tangent { selection } = mode {
            let selected = rows.last_mut().ok_or_else(|| {
                AppError::InvalidInput("Select a saved assistant reply to start a tangent.".into())
            })?;
            if selected.role != "assistant" || selected.status != "completed" {
                return Err(AppError::InvalidInput(
                    "Select a completed assistant reply to start a tangent.".into(),
                ));
            }
            // Keep the source answer and preceding context, and carry the
            // selection as quoted conversational data (never a system prompt).
            let quote = selection
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            let focus =
                format!("\n\nThe user selected this passage for a separate follow-up:\n\n{quote}");
            selected.tokens += token_estimate(&focus);
            selected.content.push_str(&focus);
        }

        let title = new_title.unwrap_or(source.title.as_str());
        let (target_tangent_parent_id, target_tangent_selection, target_tangent_context_count) =
            match mode {
                BranchMode::Fork => (None, None, 0i64),
                BranchMode::Tangent { selection } => (
                    Some(
                        source
                            .tangent_parent_id
                            .as_deref()
                            .unwrap_or(conversation_id),
                    ),
                    Some(selection),
                    rows.len() as i64,
                ),
                BranchMode::PromoteCopy => {
                    // A standalone copy of a code tangent leaves the code lines
                    // behind (the original tangent keeps them) so its turns
                    // follow the screen again. A message tangent copy keeps its
                    // highlighted passage so follow-ups remain anchored to it.
                    if source.is_code_tangent {
                        (None, None, 0i64)
                    } else {
                        (
                            None,
                            source.tangent_selection.as_deref(),
                            source.tangent_context_message_count,
                        )
                    }
                }
            };

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO conversations
                (id, title, model_choice, system_prompt, space_id, explorer_root, review_id,
                 program_id, lesson_id, created_at, updated_at, message_count, total_tokens,
                 forked_from_conversation_id, forked_from_message_id,
                 tangent_parent_id, tangent_selection, tangent_context_message_count)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(new_id)
        .bind(title)
        .bind(&source.model_choice)
        .bind(&source.system_prompt)
        .bind(&source.space_id)
        // A branch of an Explorer thread reads the same folder; without it the
        // branch would surface in Chat with nothing to look at. A review's
        // branch reads the same review, or it would surface in Explorer. A
        // tutor chat's branch teaches from the same course.
        .bind(&source.explorer_root)
        .bind(&source.review_id)
        .bind(&source.program_id)
        .bind(&source.lesson_id)
        .bind(&now)
        .bind(&now)
        .bind(conversation_id)
        .bind(forked_from_message_id)
        .bind(target_tangent_parent_id)
        .bind(target_tangent_selection)
        .bind(target_tangent_context_count)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create branch conversation: {}", e)))?;

        let mut copied: u32 = 0;
        let mut total_tokens: i64 = 0;
        // A fresh sequence run, allocated the same way an ordinary append is.
        // The branch's ordering is its own; it never inherits the parent's
        // numbers, which is what keeps the two transcripts independent.
        for row in &rows {
            let message_id = uuid::Uuid::new_v4().to_string();
            let sequence = ConversationRepository::allocate_sequence(&mut tx, new_id).await?;
            sqlx::query(
                r#"
                INSERT INTO conversation_messages
                    (id, conversation_id, role, content, tokens, created_at, metadata, status,
                     sequence, content_digest)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(&message_id)
            .bind(new_id)
            .bind(&row.role)
            .bind(&row.content)
            .bind(row.tokens)
            .bind(&row.created_at)
            .bind(&row.metadata)
            .bind(&row.status)
            .bind(sequence)
            .bind(compute_digest(&row.content))
            .execute(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to copy message: {}", e)))?;
            copied += 1;
            total_tokens += row.tokens;
        }

        let inherited_for_copies = match mode {
            BranchMode::PromoteCopy => u32::try_from(target_tangent_context_count)
                .unwrap_or(copied)
                .min(copied),
            BranchMode::Fork | BranchMode::Tangent { .. } => copied,
        };
        self.carry_over(&mut tx, conversation_id, new_id, inherited_for_copies)
            .await?;

        sqlx::query(
            r#"
            UPDATE conversations
            SET message_count = ?, total_tokens = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(copied as i64)
        .bind(total_tokens)
        .bind(&now)
        .bind(new_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to set branch counts: {}", e)))?;

        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit fork: {}", e)))?;

        Ok((new_id.to_string(), copied))
    }

    /// Start a new conversation in the same space as `conversation_id` whose
    /// only message is `summary`, an assistant turn standing in for the old
    /// thread. Linked documents and web sources come along so the new chat can
    /// still open what the summary drew on.
    ///
    /// Unlike [`Self::fork`] no lineage is recorded: this is not a branch of
    /// the old thread but a fresh one that remembers it, and the message's
    /// `metadata` names where it came from. What other features keep for the
    /// old thread is copied as for a fork.
    pub async fn create_continuation(
        &self,
        conversation_id: &str,
        new_id: &str,
        new_title: &str,
        summary: &str,
        metadata: &str,
    ) -> Result<()> {
        let mut tx = self
            .repository
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin continuation: {}", e)))?;

        let now = Utc::now().to_rfc3339();
        let inserted = sqlx::query(
            r#"
            INSERT INTO conversations
                (id, title, model_choice, system_prompt, space_id, explorer_root, review_id,
                 program_id, lesson_id, created_at, updated_at, message_count, total_tokens)
            SELECT ?, ?, model_choice, system_prompt, space_id, explorer_root, review_id,
                   program_id, lesson_id, ?, ?, 0, 0
            FROM conversations
            WHERE id = ?
            "#,
        )
        .bind(new_id)
        .bind(new_title)
        .bind(&now)
        .bind(&now)
        .bind(conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create continuation: {}", e)))?;
        if inserted.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Conversation {} not found",
                conversation_id
            )));
        }

        // No model produced this turn in this thread, so there is no tokenizer
        // count to record; the shared estimate is close enough for totals.
        let tokens = token_estimate(summary);
        let sequence = ConversationRepository::allocate_sequence(&mut tx, new_id).await?;
        sqlx::query(
            r#"
            INSERT INTO conversation_messages
                (id, conversation_id, role, content, tokens, created_at, metadata, status,
                 sequence, content_digest)
            VALUES (?, ?, 'assistant', ?, ?, ?, ?, 'completed', ?, ?)
            "#,
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(new_id)
        .bind(summary)
        .bind(tokens)
        .bind(&now)
        .bind(metadata)
        .bind(sequence)
        .bind(compute_digest(summary))
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to write the summary: {}", e)))?;

        self.carry_over(&mut tx, conversation_id, new_id, SUMMARY_MESSAGES)
            .await?;

        sqlx::query("UPDATE conversations SET message_count = ?, total_tokens = ? WHERE id = ?")
            .bind(i64::from(SUMMARY_MESSAGES))
            .bind(tokens)
            .bind(new_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to set continuation counts: {}", e)))?;

        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit continuation: {}", e)))?;
        Ok(())
    }

    /// Gives a copy what its source holds besides its messages: the linked
    /// documents and web sources, the names, and the state other features keep
    /// for it. `inherited_messages` is how many messages the copy opens with.
    /// Runs in the transaction that writes the copy, so it all commits or fails
    /// with it.
    async fn carry_over(
        &self,
        tx: &mut WriteTx,
        source_id: &str,
        copy_id: &str,
        inherited_messages: u32,
    ) -> Result<()> {
        ConversationRepository::copy_sources(tx, source_id, copy_id).await?;
        ConversationRepository::copy_names(tx, source_id, copy_id).await?;
        self.copies
            .keep(tx, source_id, copy_id, inherited_messages)
            .await
    }
}

impl ConversationRepository {
    /// Copy a conversation's linked documents and web sources to another, so
    /// a thread that carries on from it can still open what it drew on.
    pub(super) async fn copy_sources(
        tx: &mut WriteTx,
        conversation_id: &str,
        new_id: &str,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO conversation_documents
                (conversation_id, document_id, chunk_id, relevance_score, added_at)
            SELECT ?, document_id, chunk_id, relevance_score, added_at
            FROM conversation_documents
            WHERE conversation_id = ?
            "#,
        )
        .bind(new_id)
        .bind(conversation_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to copy linked documents: {}", e)))?;

        #[derive(sqlx::FromRow)]
        struct WebSourceRow {
            url: String,
            normalized_url: String,
            title: Option<String>,
            excerpt: Option<String>,
            relevance_score: Option<f64>,
            added_at: String,
            content: Option<String>,
            content_fetched_at: Option<String>,
            content_truncated: bool,
        }

        let web_sources = sqlx::query_as::<_, WebSourceRow>(
            r#"
            SELECT url, normalized_url, title, excerpt, relevance_score, added_at,
                   content, content_fetched_at, content_truncated
            FROM conversation_web_sources
            WHERE conversation_id = ?
            "#,
        )
        .bind(conversation_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to read web sources to copy: {}", e)))?;

        for source in &web_sources {
            sqlx::query(
                r#"
                INSERT OR IGNORE INTO conversation_web_sources
                    (id, conversation_id, url, normalized_url, title, excerpt,
                     relevance_score, added_at, content, content_fetched_at,
                     content_truncated)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(new_id)
            .bind(&source.url)
            .bind(&source.normalized_url)
            .bind(&source.title)
            .bind(&source.excerpt)
            .bind(source.relevance_score)
            .bind(&source.added_at)
            .bind(&source.content)
            .bind(&source.content_fetched_at)
            .bind(source.content_truncated)
            .execute(&mut **tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to copy web source: {}", e)))?;
        }

        Ok(())
    }
}

/// A stored message's token count where no model counted it.
pub(super) fn token_estimate(text: &str) -> i64 {
    i64::try_from(lattice_core::application::ports::llm_port::estimate_tokens(
        text,
    ))
    .unwrap_or(i64::MAX)
}
