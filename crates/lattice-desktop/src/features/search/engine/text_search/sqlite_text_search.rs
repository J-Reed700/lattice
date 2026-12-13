//! SQLite FTS5 text search behind [`TextSearchPort`].
//!
//! The scoped sibling of [`BM25Search`]: same indexes, same term handling
//! (both go through [`fts_query`]), but this one applies workspace and
//! document scope inside the SQL and reports the port's DTO. Chat retrieval
//! needs the scoping; direct search needs the richer document metadata. Only
//! direct search honours hand-written FTS5 syntax; chat queries never do.
//!
//! [`BM25Search`]: crate::features::search::engine::bm25::BM25Search

use crate::features::search::engine::fts_query;
use async_trait::async_trait;
use lattice_core::application::contracts::search::SearchResultRecord;
use lattice_core::application::ports::TextSearchPort;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use std::collections::HashSet;

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[tokio::test]
    async fn selected_document_filter_runs_before_limit() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
            CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
            CREATE VIRTUAL TABLE chunks_trigram USING fts5(chunk_id UNINDEXED, content, tokenize='trigram');
            INSERT INTO text_chunks VALUES ('a','other','patent'), ('b','selected','patent manual introduction');
            INSERT INTO chunks_fts SELECT id,content FROM text_chunks;
            INSERT INTO chunks_trigram SELECT id,content FROM text_chunks;
            INSERT INTO document_space_memberships VALUES ('other','space'),('selected','space');")
            .execute(&pool).await.unwrap();
        let search = SqliteTextSearch::new(Database::new(pool));
        let allowed = HashSet::from(["selected".into()]);
        for space in [None, Some("space")] {
            let hits = search
                .search_scoped("patent", 1, space, Some(&allowed))
                .await
                .unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].doc_id, "selected");
        }
        assert!(search
            .search_scoped("patent", 1, Some("other_space"), Some(&allowed))
            .await
            .unwrap()
            .is_empty());
        assert!(search
            .search_scoped("patent", 1, None, Some(&HashSet::new()))
            .await
            .unwrap()
            .is_empty());
    }

    /// A space's whole document list arrives here as the allow-list, so it
    /// must not cost one SQL variable per document: SQLite allows 32,766.
    #[tokio::test]
    async fn an_allow_list_larger_than_sqlites_variable_limit_still_searches() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
            CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
            CREATE VIRTUAL TABLE chunks_trigram USING fts5(chunk_id UNINDEXED, content, tokenize='trigram');
            INSERT INTO text_chunks VALUES ('a','other','patent'), ('b','doc-7','patent manual');
            INSERT INTO chunks_fts SELECT id,content FROM text_chunks;
            INSERT INTO chunks_trigram SELECT id,content FROM text_chunks;")
            .execute(&pool).await.unwrap();
        let allowed: HashSet<String> = (0..40_000).map(|n| format!("doc-{n}")).collect();

        let hits = SqliteTextSearch::new(Database::new(pool))
            .search_scoped("patent", 5, None, Some(&allowed))
            .await
            .unwrap();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].doc_id, "doc-7");
    }

    /// From a real turn: markdown emphasis made the query look like explicit
    /// FTS syntax, FTS5 read `- The` as a column filter, and the keyword branch
    /// failed with "no such column: The" instead of falling back.
    #[tokio::test]
    async fn prose_that_fts5_reads_as_a_column_filter_still_searches() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
            CREATE TABLE documents(id TEXT, owner_conversation_id TEXT);
            CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
            INSERT INTO text_chunks VALUES ('a','silo','a giant underground structure of many levels');
            INSERT INTO chunks_fts SELECT id,content FROM text_chunks;")
            .execute(&pool).await.unwrap();
        let search = SqliteTextSearch::new(Database::new(pool));

        let hits = search
            .search_scoped(
                "The world and its rules - The Silo is a giant underground structure of **144 levels**",
                5,
                None,
                None,
            )
            .await
            .unwrap();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].doc_id, "silo");
    }

    #[tokio::test]
    async fn a_vault_wide_search_leaves_chat_attachments_out_before_the_limit() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
            CREATE TABLE documents(id TEXT, owner_conversation_id TEXT);
            CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
            CREATE VIRTUAL TABLE chunks_trigram USING fts5(chunk_id UNINDEXED, content, tokenize='trigram');
            INSERT INTO documents VALUES ('library', NULL), ('attached', 'some-chat');
            INSERT INTO text_chunks VALUES ('a','attached','patent patent patent'), ('l','library','patent manual');
            INSERT INTO chunks_fts SELECT id,content FROM text_chunks;
            INSERT INTO chunks_trigram SELECT id,content FROM text_chunks;")
            .execute(&pool).await.unwrap();
        let search = SqliteTextSearch::new(Database::new(pool));

        let vault_wide = search.search_scoped("patent", 1, None, None).await.unwrap();
        assert_eq!(vault_wide.len(), 1);
        assert_eq!(vault_wide[0].doc_id, "library");

        let allowed = HashSet::from(["attached".to_owned()]);
        let chat = search
            .search_scoped("patent", 1, None, Some(&allowed))
            .await
            .unwrap();
        assert_eq!(chat[0].doc_id, "attached");
    }
}

/// SQLite-based text search implementation using FTS5
///
/// Uses the chunks_fts and chunks_trigram virtual tables, which are kept in
/// sync with text_chunks by triggers (see the schema migration).
pub struct SqliteTextSearch {
    database: Database,
    header_weight: f64,
}

impl SqliteTextSearch {
    /// Create a new SQLite text search instance
    pub fn new(database: Database) -> Self {
        Self {
            database,
            header_weight: fts_query::HEADER_BM25_WEIGHT,
        }
    }

    /// Weigh the header column by `weight` instead of
    /// [`fts_query::HEADER_BM25_WEIGHT`]. The retrieval evaluation sweeps it;
    /// the application never calls this.
    #[must_use]
    pub fn with_header_weight(mut self, weight: f64) -> Self {
        self.header_weight = weight;
        self
    }
}

#[async_trait]
impl TextSearchPort for SqliteTextSearch {
    async fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchResultRecord>> {
        self.search_scoped(query, top_k, None, None).await
    }

    async fn search_scoped(
        &self,
        query: &str,
        top_k: usize,
        space_id: Option<&str>,
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        // Never the raw passthrough `normalize` allows. Every query here is a
        // chat message, a planner rewrite or a model's tool call, so a quote in
        // `Explain "attention" in the paper` is prose, not a phrase operator:
        // passed through, it became an AND over every word and found nothing.
        let Some(normalized) = fts_query::strict_tokenize(query) else {
            return Ok(Vec::new());
        };

        if allowed_document_ids.is_some_and(HashSet::is_empty) || top_k == 0 {
            return Ok(Vec::new());
        }
        let mut results = super::repository::scoped_hits(
            &self.database,
            self.header_weight,
            &normalized,
            top_k,
            space_id,
            allowed_document_ids,
        )
        .await?;
        if let Some(scope) = allowed_document_ids {
            results.retain(|result| scope.contains(&result.doc_id));
        }
        if results.len() > top_k {
            results.truncate(top_k);
        }
        Ok(results)
    }

    async fn index_document(&self, _id: &str, _content: &str) -> Result<()> {
        // No-op: both FTS5 tables are synced by the text_chunks triggers.
        Ok(())
    }

    async fn index_batch(&self, _documents: &[(&str, &str)]) -> Result<()> {
        // No-op: both FTS5 tables are synced by the text_chunks triggers.
        Ok(())
    }

    async fn remove_document(&self, _id: &str) -> Result<()> {
        // No-op: both FTS5 tables are synced by the text_chunks triggers.
        Ok(())
    }

    async fn clear(&self) -> Result<()> {
        // Both chunk-level indexes, or the next query answers from a stale one.
        super::repository::clear_chunk_indexes(&self.database).await
    }

    async fn count(&self) -> Result<usize> {
        super::repository::chunk_index_count(&self.database).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::SqlitePool;

    async fn corpus() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
             CREATE TABLE documents(id TEXT, owner_conversation_id TEXT);
             CREATE TABLE document_space_memberships(document_id TEXT, space_id TEXT);
             CREATE TABLE chunk_fts_rowids(
                fts_rowid INTEGER PRIMARY KEY,
                chunk_id TEXT NOT NULL UNIQUE
             );
             CREATE VIRTUAL TABLE chunks_fts USING fts5(
                chunk_id UNINDEXED, content,
                tokenize='porter unicode61 remove_diacritics 2');
             CREATE VIRTUAL TABLE chunks_trigram USING fts5(
                chunk_id UNINDEXED, content, tokenize='trigram');
             INSERT INTO text_chunks VALUES
                ('a','doc-a','Incident ERR-4012 raised in 2026 after a 429 response'),
                ('b','doc-b','日本語サポート時間。担当チームは月曜日から金曜日まで対応します。'),
                ('c','doc-c','Политика хранения резервных копий'),
                ('d','doc-d','El horario de atención en español incluye los sábados');
             INSERT INTO chunk_fts_rowids(chunk_id) SELECT id FROM text_chunks;
             INSERT INTO chunks_fts(rowid, chunk_id, content)
                SELECT m.fts_rowid, c.id, c.content
                FROM text_chunks c JOIN chunk_fts_rowids m ON m.chunk_id = c.id;
             INSERT INTO chunks_trigram(rowid, chunk_id, content)
                SELECT m.fts_rowid, c.id, c.content
                FROM text_chunks c JOIN chunk_fts_rowids m ON m.chunk_id = c.id;",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool
    }

    async fn top(query: &str) -> Option<String> {
        let search = SqliteTextSearch::new(Database::new(corpus().await));
        search
            .search_scoped(query, 5, None, None)
            .await
            .unwrap()
            .first()
            .map(|hit| hit.doc_id.clone())
    }

    #[tokio::test]
    async fn numeric_cyrillic_and_accented_queries_all_reach_the_index() {
        assert_eq!(top("4012").await.as_deref(), Some("doc-a"));
        assert_eq!(top("429").await.as_deref(), Some("doc-a"));
        assert_eq!(top("политика хранения").await.as_deref(), Some("doc-c"));
        assert_eq!(top("horario español").await.as_deref(), Some("doc-d"));
    }

    #[tokio::test]
    async fn a_japanese_substring_query_uses_the_trigram_index() {
        assert_eq!(top("日本語サポート").await.as_deref(), Some("doc-b"));
        assert_eq!(top("金曜日").await.as_deref(), Some("doc-b"));
    }

    #[tokio::test]
    async fn hostile_and_empty_queries_do_not_error() {
        let search = SqliteTextSearch::new(Database::new(corpus().await));
        for query in [
            "",
            "  ",
            "!!!",
            "incident\" OR chunks_fts MATCH \"response",
            "alpha NEAR(beta gamma) AND NOT delta",
            "col:value -minus (paren)",
        ] {
            let hits = search.search_scoped(query, 5, None, None).await;
            assert!(hits.is_ok(), "query {query:?} errored: {hits:?}");
        }
    }

    /// A quote in a chat question is prose. Taken as FTS syntax, the question
    /// became an AND over every word and the keyword branch found nothing.
    #[tokio::test]
    async fn a_quoted_word_in_a_question_does_not_turn_the_query_into_an_and() {
        assert_eq!(
            top("Explain \"4012\" in the incident report")
                .await
                .as_deref(),
            Some("doc-a")
        );
    }

    /// The header column is weighed on its own: the same word counts for more
    /// in a chunk's context prefix than in its body at the shipped weight, and
    /// the weight applies to `header`, not to `content`.
    #[tokio::test]
    async fn the_header_column_carries_its_own_weight() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE text_chunks(id TEXT, document_id TEXT, content TEXT);
             CREATE TABLE documents(id TEXT, owner_conversation_id TEXT);
             CREATE VIRTUAL TABLE chunks_fts USING fts5(
                chunk_id UNINDEXED, content, header,
                tokenize='porter unicode61 remove_diacritics 2');
             INSERT INTO text_chunks VALUES
                ('titled','doc-titled','quarterly figures for the region'),
                ('body','doc-body','retention quarterly figures for the region');
             INSERT INTO chunks_fts VALUES
                ('titled','quarterly figures for the region','Retention handbook'),
                ('body','retention quarterly figures for the region','Regional notes');
             INSERT INTO text_chunks VALUES ('other','doc-other','unrelated words');
             INSERT INTO chunks_fts VALUES ('other','unrelated words','Misc');",
        )
        .execute(&pool)
        .await
        .unwrap();
        let db = Database::new(pool.clone());
        let first = |search: SqliteTextSearch| async move {
            search
                .search_scoped("retention", 5, None, None)
                .await
                .unwrap()[0]
                .doc_id
                .clone()
        };
        assert_eq!(first(SqliteTextSearch::new(db.clone())).await, "doc-titled");
        assert_eq!(
            first(SqliteTextSearch::new(db.clone()).with_header_weight(0.25)).await,
            "doc-body"
        );
    }

    #[tokio::test]
    async fn clearing_empties_both_indexes() {
        let pool = corpus().await;
        let search = SqliteTextSearch::new(Database::new(pool.clone()));
        search.clear().await.unwrap();
        assert!(search
            .search_scoped("incident", 5, None, None)
            .await
            .unwrap()
            .is_empty());
        assert!(search
            .search_scoped("日本語サポート", 5, None, None)
            .await
            .unwrap()
            .is_empty());
        let rowid_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunk_fts_rowids")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rowid_rows, 0);
    }

    #[tokio::test]
    async fn clearing_leaves_the_words_index_alone_when_the_trigram_index_cannot_be_cleared() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect(":memory:")
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED, content);
             INSERT INTO chunks_fts(chunk_id, content) VALUES ('a', 'alpha');",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert!(SqliteTextSearch::new(Database::new(pool.clone()))
            .clear()
            .await
            .is_err());

        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks_fts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }
}
