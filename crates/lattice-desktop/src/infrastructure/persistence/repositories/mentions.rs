//! Mention Repository Implementation
//!
//! Implements MentionRepositoryPort for extracting and storing document mentions.
//!
//! # Features
//! - Extract @mentions and `[[wikilinks]]` from text
//! - Store mentions in database with context
//! - Search mentions and get backlinks

use async_trait::async_trait;
use chrono::Utc;
use lattice_core::application::ports::mention_repository_port::{
    MentionData, MentionRepositoryPort, MentionWithContextData,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, Page, WriteTx};
use lazy_regex::regex;
use sqlx::Row;
use std::collections::HashMap;
use uuid::Uuid;

// Compile regexes at compile-time for performance and safety
// Note: lazy_regex::regex! validates at compile-time, eliminating runtime panics
fn at_mention_regex() -> &'static regex::Regex {
    regex!(r"@\[([^\]]+)\]")
}

fn wikilink_regex() -> &'static regex::Regex {
    regex!(r"\[\[([^\]]+)\]\]")
}

/// A mention and its surrounding snippet extracted from document text before
/// acquiring the SQLite write lock.
#[derive(Debug, Clone)]
pub struct ExtractedMention {
    pub name: String,
    pub mention_type: String,
    pub context: String,
    pub position: i64,
}

fn extract_context_for(text: &str, position: usize) -> String {
    let start = text.floor_char_boundary(position.saturating_sub(50));
    let end = text.ceil_char_boundary(position.saturating_add(50).min(text.len()));
    text.get(start..end).unwrap_or_default().to_string()
}

/// SQLite implementation of MentionRepositoryPort
#[derive(Clone)]
pub struct MentionRepository {
    db: Database,
}

impl MentionRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Extract context around a mention position
    #[cfg(test)]
    fn extract_context(&self, text: &str, position: usize) -> String {
        extract_context_for(text, position)
    }

    /// Extract `@[person]` mentions and `[[wikilinks]]` with surrounding
    /// context snippets without touching the database.
    pub fn extract_mentions(text: &str) -> Vec<ExtractedMention> {
        let mut mentions = Vec::new();

        for cap in at_mention_regex().captures_iter(text) {
            // Defensive: groups 0 and 1 should always exist for captures_iter matches,
            // but we handle gracefully to avoid production panics
            let (Some(full_match), Some(name_match)) = (cap.get(0), cap.get(1)) else {
                tracing::warn!("Regex capture missing group for @mention - skipping");
                continue;
            };
            let position = full_match.start();
            mentions.push(ExtractedMention {
                name: name_match.as_str().to_string(),
                mention_type: "person".to_string(),
                context: extract_context_for(text, position),
                position: position as i64,
            });
        }

        for cap in wikilink_regex().captures_iter(text) {
            // Defensive: groups 0 and 1 should always exist for captures_iter matches,
            // but we handle gracefully to avoid production panics
            let (Some(full_match), Some(name_match)) = (cap.get(0), cap.get(1)) else {
                tracing::warn!("Regex capture missing group for wikilink - skipping");
                continue;
            };
            let position = full_match.start();
            mentions.push(ExtractedMention {
                name: name_match.as_str().to_string(),
                mention_type: "wikilink".to_string(),
                context: extract_context_for(text, position),
                position: position as i64,
            });
        }

        mentions
    }

    /// Extract mentions from text using regex patterns
    #[cfg(test)]
    fn extract_mentions_from_text(&self, text: &str) -> HashMap<String, Vec<(String, usize)>> {
        let mut mentions: HashMap<String, Vec<(String, usize)>> = HashMap::new();

        for cap in at_mention_regex().captures_iter(text) {
            // Defensive: groups 0 and 1 should always exist for captures_iter matches,
            // but we handle gracefully to avoid production panics
            let (Some(full_match), Some(name_match)) = (cap.get(0), cap.get(1)) else {
                tracing::warn!("Regex capture missing group for @mention - skipping");
                continue;
            };
            let name = name_match.as_str().to_string();
            let position = full_match.start();

            mentions
                .entry("person".to_string())
                .or_default()
                .push((name, position));
        }

        for cap in wikilink_regex().captures_iter(text) {
            // Defensive: groups 0 and 1 should always exist for captures_iter matches,
            // but we handle gracefully to avoid production panics
            let (Some(full_match), Some(name_match)) = (cap.get(0), cap.get(1)) else {
                tracing::warn!("Regex capture missing group for wikilink - skipping");
                continue;
            };
            let name = name_match.as_str().to_string();
            let position = full_match.start();

            mentions
                .entry("wikilink".to_string())
                .or_default()
                .push((name, position));
        }

        mentions
    }

    async fn upsert_mention(
        tx: &mut WriteTx,
        name: &str,
        mention_type: &str,
        metadata: Option<&str>,
    ) -> Result<MentionData, AppError> {
        let id = Uuid::new_v4().to_string();
        let created_at = Utc::now().to_rfc3339();

        let row = sqlx::query!(
            r#"
            INSERT INTO mentions (id, name, type, metadata, created_at)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(name) DO UPDATE SET
                type = excluded.type,
                metadata = excluded.metadata
            RETURNING id, name, type, metadata, created_at
            "#,
            id,
            name,
            mention_type,
            metadata,
            created_at
        )
        .fetch_one(&mut **tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create mention: {}", e)))?;

        Ok(MentionData {
            id: row.id.ok_or_else(|| {
                AppError::Database(
                    "Failed to create mention: missing id in RETURNING row".to_string(),
                )
            })?,
            name: row.name,
            mention_type: row.r#type,
            metadata: row.metadata,
            created_at: row.created_at,
        })
    }

    /// Clear all mentions for a document (for reindexing)
    async fn clear_document_mentions(tx: &mut WriteTx, document_id: &str) -> Result<()> {
        sqlx::query!(
            "DELETE FROM document_mentions WHERE document_id = ?",
            document_id
        )
        .execute(&mut **tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to clear mentions: {}", e)))?;
        Ok(())
    }

    /// Replace a document's mentions inside the caller's unit of work using
    /// pre-extracted mentions, batching both `mentions` upserts and
    /// `document_mentions` link inserts.
    pub async fn store_extracted_mentions_in(
        tx: &mut WriteTx,
        document_id: &str,
        extracted: &[ExtractedMention],
    ) -> Result<Vec<MentionWithContextData>, AppError> {
        Self::clear_document_mentions(tx, document_id).await?;
        if extracted.is_empty() {
            return Ok(Vec::new());
        }

        // Deduplicate by unique `name` (last occurrence wins for `type`),
        // matching the unique index on `mentions(name)`.
        let mut unique_index: HashMap<&str, usize> = HashMap::new();
        let mut unique_mentions: Vec<(&str, &str)> = Vec::new();
        for item in extracted {
            if let Some(&idx) = unique_index.get(item.name.as_str()) {
                if let Some(slot) = unique_mentions.get_mut(idx) {
                    slot.1 = item.mention_type.as_str();
                }
            } else {
                unique_index.insert(item.name.as_str(), unique_mentions.len());
                unique_mentions.push((item.name.as_str(), item.mention_type.as_str()));
            }
        }

        let created_at = Utc::now().to_rfc3339();
        let mut mention_by_name: HashMap<String, MentionData> =
            HashMap::with_capacity(unique_mentions.len());

        // SQLite's SQLITE_MAX_VARIABLE_NUMBER caps bound parameters per
        // statement (5 bound columns per `mentions` row).
        const MENTION_BATCH_ROWS: usize =
            lattice_core::shared::persistence::bind_limit::rows_per_statement(5, 0);

        for batch in unique_mentions.chunks(MENTION_BATCH_ROWS) {
            let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "INSERT INTO mentions (id, name, type, metadata, created_at) ",
            );
            query.push_values(batch, |mut builder, (name, mention_type)| {
                builder
                    .push_bind(Uuid::new_v4().to_string())
                    .push_bind(*name)
                    .push_bind(*mention_type)
                    .push_bind(Option::<&str>::None)
                    .push_bind(&created_at);
            });
            query.push(
                " ON CONFLICT(name) DO UPDATE SET \
                 type = excluded.type, metadata = excluded.metadata \
                 RETURNING id, name, type, metadata, created_at",
            );
            let rows = query
                .build()
                .fetch_all(&mut **tx)
                .await
                .map_err(|e| AppError::Database(format!("Failed to create mention: {}", e)))?;

            for row in rows {
                let id = row
                    .try_get::<Option<String>, _>("id")
                    .map_err(|e| AppError::Database(format!("Failed to load mention id: {}", e)))?
                    .ok_or_else(|| {
                        AppError::Database(
                            "Failed to create mention: missing id in RETURNING row".to_string(),
                        )
                    })?;
                let name: String = row.try_get("name").map_err(|e| {
                    AppError::Database(format!("Failed to load mention name: {}", e))
                })?;
                let mention = MentionData {
                    id,
                    name: name.clone(),
                    mention_type: row.try_get("type").map_err(|e| {
                        AppError::Database(format!("Failed to load mention type: {}", e))
                    })?,
                    metadata: row.try_get("metadata").map_err(|e| {
                        AppError::Database(format!("Failed to load mention metadata: {}", e))
                    })?,
                    created_at: row.try_get("created_at").map_err(|e| {
                        AppError::Database(format!("Failed to load mention created_at: {}", e))
                    })?,
                };
                mention_by_name.insert(name, mention);
            }
        }

        let mut results = Vec::with_capacity(extracted.len());
        for item in extracted {
            let mention = mention_by_name.get(&item.name).cloned().ok_or_else(|| {
                AppError::Database(format!(
                    "Failed to resolve upserted mention '{}'",
                    item.name
                ))
            })?;
            results.push(MentionWithContextData {
                mention,
                document_id: document_id.to_string(),
                context: Some(item.context.clone()),
                position: Some(item.position),
            });
        }

        // SQLite's SQLITE_MAX_VARIABLE_NUMBER caps bound parameters per
        // statement (6 bound columns per `document_mentions` link row).
        const LINK_BATCH_ROWS: usize =
            lattice_core::shared::persistence::bind_limit::rows_per_statement(6, 0);

        for batch in results.chunks(LINK_BATCH_ROWS) {
            let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "INSERT INTO document_mentions (id, document_id, mention_id, context, position, created_at) ",
            );
            query.push_values(batch, |mut builder, item| {
                builder
                    .push_bind(Uuid::new_v4().to_string())
                    .push_bind(document_id)
                    .push_bind(&item.mention.id)
                    .push_bind(item.context.as_deref())
                    .push_bind(item.position)
                    .push_bind(&created_at);
            });
            query
                .build()
                .execute(&mut **tx)
                .await
                .map_err(|e| AppError::Database(format!("Failed to link mention: {}", e)))?;
        }

        Ok(results)
    }

    /// Replace a document's mentions inside the caller's unit of work.
    pub async fn extract_and_store_mentions_in(
        &self,
        tx: &mut WriteTx,
        document_id: &str,
        text: &str,
    ) -> Result<Vec<MentionWithContextData>, AppError> {
        let extracted = Self::extract_mentions(text);
        Self::store_extracted_mentions_in(tx, document_id, &extracted).await
    }

    /// Extract @mentions and `[[wikilinks]]` from text and store them.
    ///
    /// This is a public wrapper for the trait method, allowing direct calls
    /// on MentionRepository instances without going through the trait.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if storage operations fail
    pub async fn extract_and_store_mentions(
        &self,
        document_id: &str,
        text: &str,
    ) -> Result<Vec<MentionWithContextData>, AppError> {
        MentionRepositoryPort::extract_and_store_mentions(self, document_id, text).await
    }
}

#[async_trait]
impl MentionRepositoryPort for MentionRepository {
    async fn create_mention(
        &self,
        name: &str,
        mention_type: &str,
        metadata: Option<&str>,
    ) -> Result<MentionData, AppError> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to create mention: {}", e)))?;
        let mention = Self::upsert_mention(&mut tx, name, mention_type, metadata).await?;
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to create mention: {}", e)))?;
        Ok(mention)
    }

    async fn find_mention_by_name(&self, name: &str) -> Result<Option<MentionData>, AppError> {
        let mut read = self.db.begin_read().await?;
        let row = sqlx::query!(
            r#"
            SELECT id, name, type, metadata, created_at
            FROM mentions
            WHERE name = ?
            "#,
            name
        )
        .fetch_optional(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to find mention: {}", e)))?;
        read.commit().await?;

        match row {
            Some(r) => {
                let id = r.id.ok_or_else(|| {
                    AppError::Database("Failed to load mention: row has NULL id".to_string())
                })?;
                Ok(Some(MentionData {
                    id,
                    name: r.name,
                    mention_type: r.r#type,
                    metadata: r.metadata,
                    created_at: r.created_at,
                }))
            }
            None => Ok(None),
        }
    }

    async fn search_mentions(&self, query: &str, page: Page) -> Result<Vec<MentionData>, AppError> {
        let search_pattern = lattice_core::shared::persistence::sql_like::contains_pattern(query);

        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query(
            r#"
            SELECT id, name, type, metadata, created_at
            FROM mentions
            WHERE name LIKE ? ESCAPE '\'
            ORDER BY name
            LIMIT ? OFFSET ?
            "#,
        )
        .bind(search_pattern)
        .bind(page.sql_limit())
        .bind(page.offset())
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to search mentions: {}", e)))?;
        read.commit().await?;

        rows.into_iter()
            .map(|r| {
                let id = r
                    .try_get::<Option<String>, _>("id")
                    .map_err(|e| AppError::Database(format!("Failed to load mention id: {}", e)))?
                    .ok_or_else(|| {
                        AppError::Database("Failed to load mention: row has NULL id".to_string())
                    })?;
                Ok(MentionData {
                    id,
                    name: r.try_get("name").map_err(|e| {
                        AppError::Database(format!("Failed to load mention name: {}", e))
                    })?,
                    mention_type: r.try_get("type").map_err(|e| {
                        AppError::Database(format!("Failed to load mention type: {}", e))
                    })?,
                    metadata: r.try_get("metadata").map_err(|e| {
                        AppError::Database(format!("Failed to load mention metadata: {}", e))
                    })?,
                    created_at: r.try_get("created_at").map_err(|e| {
                        AppError::Database(format!("Failed to load mention created_at: {}", e))
                    })?,
                })
            })
            .collect()
    }

    async fn get_mentions_by_type(&self, mention_type: &str) -> Result<Vec<MentionData>, AppError> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query!(
            r#"
            SELECT id, name, type, metadata, created_at
            FROM mentions
            WHERE type = ?
            ORDER BY name
            "#,
            mention_type
        )
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to get mentions: {}", e)))?;
        read.commit().await?;

        rows.into_iter()
            .map(|r| {
                let id = r.id.ok_or_else(|| {
                    AppError::Database("Failed to load mention: row has NULL id".to_string())
                })?;
                Ok(MentionData {
                    id,
                    name: r.name,
                    mention_type: r.r#type,
                    metadata: r.metadata,
                    created_at: r.created_at,
                })
            })
            .collect()
    }

    async fn get_mentions_for_document(
        &self,
        document_id: &str,
    ) -> Result<Vec<MentionWithContextData>, AppError> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query(
            r#"
            SELECT
                m.id, m.name, m.type, m.metadata, m.created_at,
                dm.document_id, dm.context, dm.position
            FROM mentions m
            INNER JOIN document_mentions dm ON m.id = dm.mention_id
            WHERE dm.document_id = ?
            ORDER BY dm.position
            "#,
        )
        .bind(document_id)
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to get document mentions: {}", e)))?;
        read.commit().await?;

        Ok(rows
            .into_iter()
            .map(|r| MentionWithContextData {
                mention: MentionData {
                    id: r.get("id"),
                    name: r.get("name"),
                    mention_type: r.get("type"),
                    metadata: r.get("metadata"),
                    created_at: r.get("created_at"),
                },
                document_id: r.get("document_id"),
                context: r.get("context"),
                position: r.get("position"),
            })
            .collect())
    }

    async fn get_documents_with_mention(&self, mention_id: &str) -> Result<Vec<String>, AppError> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query!(
            r#"
            SELECT DISTINCT document_id
            FROM document_mentions
            WHERE mention_id = ?
            "#,
            mention_id
        )
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to get backlinks: {}", e)))?;
        read.commit().await?;

        Ok(rows.into_iter().map(|r| r.document_id).collect())
    }

    async fn extract_and_store_mentions(
        &self,
        document_id: &str,
        text: &str,
    ) -> Result<Vec<MentionWithContextData>, AppError> {
        let extracted = Self::extract_mentions(text);
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        let results = Self::store_extracted_mentions_in(&mut tx, document_id, &extracted).await?;
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(results)
    }

    async fn update_mention(
        &self,
        id: &str,
        mention_type: Option<&str>,
        metadata: Option<&str>,
    ) -> Result<MentionData, AppError> {
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        // First, get the current mention
        let current = sqlx::query!(
            r#"
            SELECT id, name, type, metadata, created_at
            FROM mentions
            WHERE id = ?
            "#,
            id
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to fetch mention: {}", e)))?
        .ok_or_else(|| AppError::NotFound(format!("Mention not found: {}", id)))?;

        let new_type = mention_type.unwrap_or(&current.r#type);
        let new_metadata = metadata.or(current.metadata.as_deref());

        let row = sqlx::query!(
            r#"
            UPDATE mentions
            SET type = ?, metadata = ?
            WHERE id = ?
            RETURNING id, name, type, metadata, created_at
            "#,
            new_type,
            new_metadata,
            id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to update mention: {}", e)))?;
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(MentionData {
            id: row.id.ok_or_else(|| {
                AppError::Database(
                    "Failed to update mention: missing id in RETURNING row".to_string(),
                )
            })?,
            name: row.name,
            mention_type: row.r#type,
            metadata: row.metadata,
            created_at: row.created_at,
        })
    }

    async fn delete_mention(&self, id: &str) -> Result<(), AppError> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query!("DELETE FROM mentions WHERE id = ?", id)
            .execute(&mut *tx)
            .await
            .map_err(|e| AppError::Database(format!("Failed to delete mention: {}", e)))?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;
    use sqlx::SqlitePool;

    async fn create_test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new().connect(":memory:").await.unwrap();

        sqlx::query(
            r#"
            CREATE TABLE mentions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                type TEXT NOT NULL,
                metadata TEXT,
                created_at TEXT NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("CREATE UNIQUE INDEX idx_mentions_name ON mentions(name)")
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query(
            r#"
            CREATE TABLE document_mentions (
                id TEXT PRIMARY KEY,
                document_id TEXT NOT NULL,
                mention_id TEXT NOT NULL,
                context TEXT,
                position INTEGER,
                created_at TEXT NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        pool
    }

    #[tokio::test]
    async fn test_create_mention() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool));

        let mention = repo
            .create_mention("John Doe", "person", None)
            .await
            .unwrap();

        assert_eq!(mention.name, "John Doe");
        assert_eq!(mention.mention_type, "person");
    }

    #[tokio::test]
    async fn test_extract_mentions() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool));

        let text = "I met @[John Doe] and discussed [[Project Alpha]].";
        let mentions = repo.extract_mentions_from_text(text);

        assert!(mentions.contains_key("person"));
        assert!(mentions.contains_key("wikilink"));
    }

    #[tokio::test]
    async fn test_search_mentions() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool));

        repo.create_mention("Alice", "person", None).await.unwrap();
        repo.create_mention("Albert", "person", None).await.unwrap();
        repo.create_mention("Bob", "person", None).await.unwrap();

        let results = repo
            .search_mentions("Al", Page::new(Some(10), None).unwrap())
            .await
            .unwrap();
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn test_extract_and_store() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool));

        let text = "Met @[Alice] to discuss [[Rust Project]].";
        let mentions = repo.extract_and_store_mentions("doc1", text).await.unwrap();

        assert_eq!(mentions.len(), 2);
        assert!(mentions[0].context.is_some());
    }

    #[tokio::test]
    async fn a_document_keeps_its_mentions_when_storing_the_new_ones_fails() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool.clone()));
        repo.extract_and_store_mentions("doc1", "Met @[Ann].")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TRIGGER refuse_for_test BEFORE INSERT ON document_mentions WHEN NEW.position > 0 BEGIN SELECT RAISE(ABORT, 'refused for the test'); END",
        )
        .execute(&pool)
        .await
        .unwrap();

        let outcome = repo
            .extract_and_store_mentions("doc1", "@[Bob] and @[Cy]")
            .await;

        assert!(outcome.is_err());
        let linked: Vec<String> = sqlx::query_scalar(
            "SELECT m.name FROM document_mentions dm JOIN mentions m ON m.id = dm.mention_id WHERE dm.document_id = 'doc1'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(linked, vec!["Ann".to_string()]);
        let known: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mentions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(known, 1);
    }

    #[tokio::test]
    async fn test_extract_context_handles_multibyte_utf8_across_boundaries() {
        let pool = create_test_pool().await;
        let repo = MentionRepository::new(Database::new(pool));

        // Place each multi-byte UTF-8 character so it straddles `position - 50`
        // and `position + 50`:
        // - 48 ASCII bytes + multi-byte char (3 or 4 bytes) + padding => mention at byte 100
        //   (`position - 50 == 50` lands strictly inside the leading multi-byte char)
        // - `@[Alice]` (8 bytes, 100..108) + 41 ASCII bytes (108..149) + trailing multi-byte char
        //   (`position + 50 == 150` lands strictly inside the trailing multi-byte char)
        let cases = [
            ("em-dash", "—", "—"),
            ("curly quotes", "“", "”"),
            ("CJK", "漢", "字"),
            ("emoji", "🚀", "🎉"),
        ];

        for (label, leading, trailing) in cases {
            let lead_len = leading.len();
            let prefix = format!("{}{}{}", "a".repeat(48), leading, "b".repeat(52 - lead_len));
            let mention = "@[Alice]";
            let suffix = format!("{}{}tail", "c".repeat(41), trailing);
            let text = format!("{prefix}{mention}{suffix}");

            let position = text.find(mention).unwrap();
            assert_eq!(position, 100, "unexpected mention offset for {label}");
            assert!(
                !text.is_char_boundary(position - 50),
                "{label} start not mid-char"
            );
            assert!(
                !text.is_char_boundary(position + 50),
                "{label} end not mid-char"
            );

            let context = repo.extract_context(&text, position);
            assert!(
                context.contains(mention),
                "context missing mention for {label}"
            );
            assert!(
                context.contains(leading),
                "context should expand to include leading {label}"
            );
            assert!(
                context.contains(trailing),
                "context should expand to include trailing {label}"
            );

            let stored = repo
                .extract_and_store_mentions(&format!("doc-{label}"), &text)
                .await
                .unwrap();
            assert_eq!(stored.len(), 1);
            assert_eq!(stored[0].context.as_deref(), Some(context.as_str()));
        }
    }
}
