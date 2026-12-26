//! Scope, explicit user memory edits and time metadata on the same ledger.
#[path = "knowledge_scan.rs"]
mod scan;

use self::scan::{hydrate_knowledge_rows, ScanOptions};
use super::ConversationRepository;
use crate::conversation::knowledge_dto::{KnowledgeRequestDto, KnowledgeResponseDto};
use lattice_core::application::ports::conversation_memory::SHARED_RELEVANCE_FLOOR;
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeScope};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::text::informative_terms;
use lattice_store::memory_ledger::{
    self, MEMORY_POOL_SHARED_KINDS_SQL, MEMORY_STATE_READY_FILTER_SQL,
};
use sqlx::SqliteConnection;
use std::collections::HashMap;

/// Items read for one prompt at a time; a larger pool is read in pages.
const PROMPT_PAGE: usize = 1000;

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    conversation_id: String,
    conversation_title: String,
    label: String,
    kind: String,
    state: String,
    scope: String,
    learned_at: String,
    valid_from: Option<String>,
    valid_until: Option<String>,
    verified_at: Option<String>,
    forgotten: bool,
    superseded_by: Option<String>,
}

impl ConversationRepository {
    pub async fn knowledge(&self, request: &KnowledgeRequestDto) -> Result<KnowledgeResponseDto> {
        let cmd = KnowledgeCommand::try_from(request.clone())
            .map_err(|err| AppError::InvalidInput(err.to_string()))?;
        match cmd {
            KnowledgeCommand::List {
                conversation_id,
                offset,
            } => {
                self.list_knowledge(&conversation_id, offset.unwrap_or(0), false)
                    .await
            }
            command => {
                self.execute_knowledge_command(
                    &request.conversation_id,
                    command,
                    request.scope.is_some(),
                    request.offset.unwrap_or(0),
                )
                .await
            }
        }
    }

    pub async fn list_knowledge(
        &self,
        conversation: &str,
        offset: i64,
        for_prompt: bool,
    ) -> Result<KnowledgeResponseDto> {
        let mut tx = self.db.begin_read().await?;
        let response = Self::list_knowledge_on(&mut tx, conversation, offset, for_prompt).await?;
        tx.commit().await?;
        Ok(response)
    }

    async fn list_knowledge_on(
        conn: &mut SqliteConnection,
        conversation: &str,
        offset: i64,
        for_prompt: bool,
    ) -> Result<KnowledgeResponseDto> {
        let chat_pool = Self::chat_pool(&mut *conn, conversation).await?;
        let page_size = if for_prompt { PROMPT_PAGE } else { 50 };
        let sql = format!(
            "SELECT i.id,i.conversation_id,c.title AS conversation_title,i.label,i.kind,i.state,COALESCE(a.scope_kind,CASE WHEN i.kind IN ({MEMORY_POOL_SHARED_KINDS_SQL}) THEN ? ELSE 'conversation' END) AS scope,i.created_at AS learned_at,a.valid_from,a.valid_until,a.verified_at,COALESCE(a.forgotten,0) AS forgotten,i.superseded_by FROM conversation_memory_items i JOIN conversations c ON c.id=i.conversation_id LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id LEFT JOIN conversation_memory_state s ON s.conversation_id=i.conversation_id WHERE {} AND (?=0 OR (i.state='active' AND COALESCE(a.forgotten,0)=0 AND {MEMORY_STATE_READY_FILTER_SQL} AND (a.valid_from IS NULL OR julianday(a.valid_from)<=julianday('now')) AND (a.valid_until IS NULL OR julianday(a.valid_until)>julianday('now')))) ORDER BY i.created_at DESC,i.id LIMIT ? OFFSET ?",
            chat_pool.readable_by_sql(),
        );
        let mut rows = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(chat_pool.default_scope());
        for value in chat_pool.bind_values(conversation)? {
            rows = rows.bind(value);
        }
        let mut rows = rows
            .bind(for_prompt)
            .bind(page_size as i64 + 1)
            .bind(offset.max(0))
            .fetch_all(&mut *conn)
            .await?;
        let has_more = rows.len() > page_size;
        rows.truncate(page_size);
        let mut message_cache = HashMap::new();
        let items = hydrate_knowledge_rows(
            conn,
            conversation,
            &chat_pool,
            rows,
            for_prompt,
            None,
            &mut message_cache,
        )
        .await?;
        let raw: Option<String> = sqlx::query_scalar("SELECT json_extract(metadata,'$.memory.items') FROM conversation_messages WHERE conversation_id=? AND role='assistant' AND status='completed' ORDER BY sequence DESC LIMIT 1")
            .bind(conversation).fetch_optional(&mut *conn).await?.flatten();
        let last_answer_memory_ids = raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Ok(KnowledgeResponseDto {
            items,
            has_more,
            pool: chat_pool.kind.name().into(),
            last_answer_memory_ids,
        })
    }

    async fn execute_knowledge_command(
        &self,
        conversation_id: &str,
        command: KnowledgeCommand,
        explicit_scope: bool,
        offset: i64,
    ) -> Result<KnowledgeResponseDto> {
        let mut tx = self.db.begin_write().await?;
        let chat_pool = Self::chat_pool(&mut tx, conversation_id).await?;
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

        fn resolve_scope<'a>(
            scope: &'a KnowledgeScope,
            chat_pool: &'a super::memory_pool::ChatPool,
        ) -> (Option<&'a str>, Option<&'a str>) {
            match scope {
                KnowledgeScope::Conversation => (Some("conversation"), None),
                KnowledgeScope::Pool => (Some(chat_pool.kind.name()), Some(chat_pool.key.as_str())),
                KnowledgeScope::Space(key) => (Some("space"), Some(key.as_str())),
                KnowledgeScope::Personal => (Some("personal"), None),
            }
        }

        async fn find_target_owner(
            tx: &mut lattice_core::shared::persistence::WriteTx,
            item_id: &str,
            across_chats: bool,
            conv_id: &str,
            pool: &super::memory_pool::ChatPool,
        ) -> Result<String> {
            // A correction or a forget reaches a shared item from any chat that
            // can read it. Its sharing, dates and check stay with its source —
            // except hub-inbox memories, which have no user-openable chat and
            // can therefore be verified, re-scoped, and dated from any chat in
            // that readable pool.
            let reach = if across_chats {
                pool.readable_by_sql()
            } else {
                format!(
                    r"(i.conversation_id=? OR (i.conversation_id LIKE ? ESCAPE '\' AND {}))",
                    pool.readable_by_sql()
                )
            };
            let sql = format!(
                "SELECT i.conversation_id FROM conversation_memory_items i \
                 JOIN conversations c ON c.id=i.conversation_id \
                 LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id \
                 WHERE i.id=? AND i.state='active' AND {reach}"
            );
            let mut owner =
                sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.as_str())).bind(item_id);
            if across_chats {
                for value in pool.bind_values(conv_id)? {
                    owner = owner.bind(value);
                }
            } else {
                owner = owner
                    .bind(conv_id)
                    .bind(super::conversations::INTERNAL_HUB_INBOX_LIKE);
                for value in pool.bind_values(conv_id)? {
                    owner = owner.bind(value);
                }
            }
            owner.fetch_optional(&mut **tx).await?.ok_or_else(|| {
                AppError::NotFound("Open the source conversation to change this memory".into())
            })
        }

        fn validate_text(raw: &str) -> Result<&str> {
            let max_chars = lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS;
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || (trimmed.len() > max_chars && trimmed.chars().count() > max_chars)
            {
                return Err(AppError::InvalidInput(format!(
                    "Memory must contain between 1 and {max_chars} characters of text"
                )));
            }
            Ok(trimmed)
        }

        fn validate_bounds(
            from: Option<&str>,
            until: Option<&str>,
        ) -> Result<(Option<String>, Option<String>)> {
            let valid_from = timestamp(from)?;
            let valid_until = timestamp(until)?;
            if let (Some(a), Some(b)) = (&valid_from, &valid_until) {
                if a >= b {
                    return Err(AppError::InvalidInput(
                        "Valid until must follow valid from".into(),
                    ));
                }
            }
            Ok((valid_from, valid_until))
        }

        match command {
            KnowledgeCommand::Remember {
                text,
                kind,
                scope,
                valid_from,
                valid_until,
            } => {
                if !kind.is_user_writable() {
                    return Err(AppError::InvalidInput("Choose a user memory kind".into()));
                }
                let trimmed = validate_text(&text)?;
                let (valid_from, valid_until) =
                    validate_bounds(valid_from.as_deref(), valid_until.as_deref())?;
                let (scope_kind, scope_key) = if explicit_scope {
                    resolve_scope(&scope, &chat_pool)
                } else {
                    (None, None)
                };
                memory_ledger::remember_memory_tx(
                    &mut tx,
                    memory_ledger::RememberParams {
                        conv_id: conversation_id,
                        text: trimmed,
                        kind: kind.as_str(),
                        scope_kind,
                        scope_key,
                        valid_from: valid_from.as_deref(),
                        valid_until: valid_until.as_deref(),
                        verified_at: None,
                        now: &now,
                        operation: "user_remember",
                        event_operation_id: None,
                    },
                )
                .await?;
            }
            KnowledgeCommand::Correct {
                memory_id,
                text,
                valid_from,
                valid_until,
            } => {
                let trimmed = validate_text(&text)?;
                let (valid_from, valid_until) =
                    validate_bounds(valid_from.as_deref(), valid_until.as_deref())?;
                let owner =
                    find_target_owner(&mut tx, &memory_id, true, conversation_id, &chat_pool)
                        .await?;
                memory_ledger::correct_memory_tx(
                    &mut tx,
                    memory_ledger::CorrectParams {
                        write_conv_id: conversation_id,
                        target_id: &memory_id,
                        target_owner_conv_id: &owner,
                        text: trimmed,
                        scope_kind: None,
                        scope_key: None,
                        keep_target_scope_if_none: true,
                        valid_from: valid_from.as_deref(),
                        valid_until: valid_until.as_deref(),
                        verified_at: None,
                        now: &now,
                        operation: "user_correct",
                        event_operation_id: None,
                    },
                )
                .await?;
            }
            KnowledgeCommand::SetScope { memory_id, scope } => {
                let owner =
                    find_target_owner(&mut tx, &memory_id, false, conversation_id, &chat_pool)
                        .await?;
                let (scope_kind, scope_key) = resolve_scope(&scope, &chat_pool);
                memory_ledger::set_scope_tx(
                    &mut tx,
                    &memory_id,
                    scope_kind,
                    scope_key,
                    &[conversation_id, owner.as_str()],
                    &now,
                    "user_scope",
                    None,
                )
                .await?;
            }
            KnowledgeCommand::SetDates {
                memory_id,
                valid_from,
                valid_until,
            } => {
                let (valid_from, valid_until) =
                    validate_bounds(valid_from.as_deref(), valid_until.as_deref())?;
                let owner =
                    find_target_owner(&mut tx, &memory_id, false, conversation_id, &chat_pool)
                        .await?;
                memory_ledger::set_dates_tx(
                    &mut tx,
                    &memory_id,
                    valid_from.as_deref(),
                    valid_until.as_deref(),
                    &[conversation_id, owner.as_str()],
                    &now,
                    "user_dates",
                    None,
                )
                .await?;
            }
            KnowledgeCommand::Verify { memory_id } => {
                let owner =
                    find_target_owner(&mut tx, &memory_id, false, conversation_id, &chat_pool)
                        .await?;
                memory_ledger::verify_memory_tx(
                    &mut tx,
                    &memory_id,
                    &[conversation_id, owner.as_str()],
                    &now,
                    "user_verify",
                    None,
                )
                .await?;
            }
            KnowledgeCommand::Forget { memory_id } => {
                let owner =
                    find_target_owner(&mut tx, &memory_id, true, conversation_id, &chat_pool)
                        .await?;
                memory_ledger::forget_memory_tx(
                    &mut tx,
                    &memory_id,
                    &[conversation_id, owner.as_str()],
                    &now,
                    "user_forget",
                    None,
                )
                .await?;
            }
            KnowledgeCommand::List { .. } => {
                return Err(AppError::InvalidInput("Unexpected list command".into()));
            }
        }

        let response = Self::list_knowledge_on(&mut tx, conversation_id, offset, false).await?;
        tx.commit().await?;
        Ok(response)
    }
}
fn timestamp(value: Option<&str>) -> Result<Option<String>> {
    value
        .filter(|s| !s.is_empty())
        .map(|s| {
            chrono::DateTime::parse_from_rfc3339(s)
                .map(|d| {
                    d.with_timezone(&chrono::Utc)
                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                })
                .map_err(|_| AppError::InvalidInput("Dates must be ISO 8601 timestamps".into()))
        })
        .transpose()
}

impl ConversationRepository {
    pub(super) async fn prepare_knowledge(
        &self,
        conversation: &str,
        query: &str,
    ) -> Result<lattice_core::application::ports::conversation_memory::PreparedMemory> {
        let vector = self.embed_knowledge_query(query).await;
        let mut tx = self.db.begin_read().await?;
        let revisions = Self::knowledge_revisions(&mut tx, conversation).await?;
        let chat_pool = Self::chat_pool(&mut tx, conversation).await?;
        let opts = ScanOptions {
            page_size: PROMPT_PAGE,
            require_active_and_valid: true,
            require_ready_not_forgotten: true,
            exclude_own_conversation: false,
            match_any_term: None,
        };
        let mut applicable = Vec::new();
        let mut cursor = None;
        let mut message_cache = HashMap::new();
        loop {
            let (items, next_cursor) = Self::scan_knowledge_page_on(
                &mut tx,
                conversation,
                &chat_pool,
                cursor.as_ref(),
                &opts,
                &mut message_cache,
            )
            .await?;
            applicable.extend(items);
            cursor = next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let semantic = self
            .semantic_scores_on(&mut tx, conversation, vector.as_deref())
            .await;
        tx.commit().await?;
        let terms = informative_terms(query);
        let finder = aho_corasick::AhoCorasick::new(&terms).ok();
        let mut prepared =
            lattice_core::application::ports::conversation_memory::PreparedMemory::default();
        let mut optional = Vec::new();
        for item in applicable {
            let own = item.conversation_id == conversation;
            let text=serde_json::json!({"memory_id":item.id,"source_conversation":item.conversation_id,"source_title":item.conversation_title,"scope":item.scope,"kind":item.kind,"generated_label":item.label,"learned_at":item.learned_at,"valid_from":item.valid_from,"valid_until":item.valid_until,"last_user_verified_at":item.verified_at,"evidence":item.evidence,"why_available":item.availability_reason}).to_string();
            if own
                && ["constraint", "goal", "decision", "unresolved_change"]
                    .contains(&item.kind.as_str())
            {
                prepared.mandatory.push(text);
            } else {
                let haystack = format!(
                    "{} {}",
                    item.label,
                    item.evidence
                        .iter()
                        .filter_map(|e| e.text.as_deref())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
                .to_lowercase();
                let matches = terms_contained(finder.as_ref(), &terms, &haystack);
                let meaning = semantic.get(&item.id).copied().unwrap_or(0.0);
                if own || words_shared(&terms, &haystack) > 0 || meaning >= SHARED_RELEVANCE_FLOOR {
                    optional.push((matches as f32 + meaning, item.label.to_lowercase(), text));
                }
            }
        }
        optional.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Ranked, not cut: the assembler's evidence pool decides how many fit.
        let mut seen = std::collections::HashSet::new();
        prepared.optional = optional
            .into_iter()
            .filter(|(_, label, _)| seen.insert(label.clone()))
            .map(|(_, _, text)| text)
            .collect();
        prepared.revisions = Some(revisions);
        Ok(prepared)
    }
}

/// How many distinct `terms` the lowercased `text` contains as substrings, in
/// one pass over `text` whatever the number of terms.
fn terms_contained(
    finder: Option<&aho_corasick::AhoCorasick>,
    terms: &[String],
    text: &str,
) -> usize {
    let Some(finder) = finder else {
        return terms
            .iter()
            .filter(|term| text.contains(term.as_str()))
            .count();
    };
    let mut found = vec![false; terms.len()];
    for hit in finder.find_overlapping_iter(text) {
        if let Some(slot) = found.get_mut(hit.pattern().as_usize()) {
            *slot = true;
        }
    }
    found.into_iter().filter(|seen| *seen).count()
}

/// How many of `terms` are whole words of the lowercased `text`.
fn words_shared(terms: &[String], text: &str) -> usize {
    let words: std::collections::HashSet<&str> =
        text.split(|c: char| !c.is_alphanumeric()).collect();
    terms
        .iter()
        .filter(|term| words.contains(term.as_str()))
        .count()
}

impl ConversationRepository {
    /// What another chat in the pool said that bears on `text`, most relevant
    /// first. One response cannot change more items than it has operations.
    pub(super) async fn shared_memory_items(
        &self,
        conversation: &str,
        text: &str,
    ) -> Result<Vec<lattice_core::domain::conversation::memory::MemoryItem>> {
        let terms = informative_terms(text);
        let vector = self.embed_knowledge_query(text).await;
        let mut tx = self.db.begin_read().await?;
        let chat_pool = Self::chat_pool(&mut tx, conversation).await?;
        let semantic = self
            .semantic_scores_on(&mut tx, conversation, vector.as_deref())
            .await;
        let opts = ScanOptions {
            page_size: PROMPT_PAGE,
            require_active_and_valid: true,
            require_ready_not_forgotten: true,
            exclude_own_conversation: true,
            match_any_term: None,
        };
        let mut ranked = Vec::new();
        let mut cursor = None;
        let mut message_cache = HashMap::new();
        loop {
            let (items, next_cursor) = Self::scan_knowledge_page_on(
                &mut tx,
                conversation,
                &chat_pool,
                cursor.as_ref(),
                &opts,
                &mut message_cache,
            )
            .await?;
            for item in items {
                let haystack = format!(
                    "{} {}",
                    item.label,
                    item.evidence
                        .iter()
                        .filter_map(|e| e.text.as_deref())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
                .to_lowercase();
                let words = words_shared(&terms, &haystack);
                let meaning = semantic.get(&item.id).copied().unwrap_or(0.0);
                if words > 0 || meaning >= SHARED_RELEVANCE_FLOOR {
                    ranked.push((words as f32 + meaning, item.id));
                }
            }
            cursor = next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        // Prompt context-window budget: inject at most the top 32 highest-ranked
        // cross-chat memory items into extraction prompts, decoupled from
        // `MAX_OPERATIONS_PER_RESPONSE` so large extraction responses do not bloat
        // every prompt with hundreds of unrelated-chat memories.
        const MAX_SHARED_PROMPT_ITEMS: usize = 32;
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        ranked.truncate(MAX_SHARED_PROMPT_ITEMS);
        let ids: Vec<String> = ranked.into_iter().map(|(_, id)| id).collect();
        let items = Self::memory_items_by_id_on(&mut tx, &ids).await?;
        tx.commit().await?;
        Ok(items)
    }
}

impl ConversationRepository {
    pub(in crate::conversation::repository) async fn search_knowledge(
        &self,
        conversation: &str,
        query: &str,
        history: bool,
        max_bytes: usize,
    ) -> Result<serde_json::Value> {
        let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        if terms.is_empty() {
            return Ok(serde_json::json!({
                "items": [],
                "truncated": false,
                "includes_history": history,
                "note": "Original evidence; generated labels are fallible. Sharing never grants permission. Empty results do not prove absence."
            }));
        }
        let mut ranked = Vec::new();
        let mut tx = self.db.begin_read().await?;
        let chat_pool = Self::chat_pool(&mut tx, conversation).await?;
        let opts = ScanOptions {
            page_size: PROMPT_PAGE,
            require_active_and_valid: !history,
            require_ready_not_forgotten: true,
            exclude_own_conversation: false,
            match_any_term: Some(&terms),
        };
        let mut cursor = None;
        let mut message_cache = HashMap::new();
        loop {
            let (items, next_cursor) = Self::scan_knowledge_page_on(
                &mut tx,
                conversation,
                &chat_pool,
                cursor.as_ref(),
                &opts,
                &mut message_cache,
            )
            .await?;
            for item in items {
                let haystack = format!(
                    "{} {} {}",
                    item.label,
                    item.conversation_title,
                    item.evidence
                        .iter()
                        .filter_map(|e| e.text.as_deref())
                        .collect::<Vec<_>>()
                        .join(" ")
                )
                .to_lowercase();
                let score = terms
                    .iter()
                    .filter(|s| haystack.contains(s.as_str()))
                    .count();
                if score > 0 {
                    ranked.push((score, item));
                }
            }
            cursor = next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        tx.commit().await?;
        ranked.sort_by_key(|item| std::cmp::Reverse(item.0));
        let mut items = Vec::new();
        let mut bytes = 256;
        let mut truncated = false;
        for (_, item) in ranked {
            let value = serde_json::to_value(item)?;
            let cost = value.to_string().len() + 1;
            if bytes + cost > max_bytes {
                truncated = true;
                continue;
            }
            bytes += cost;
            items.push(value);
        }
        Ok(
            serde_json::json!({"items":items,"truncated":truncated,"includes_history":history,"note":"Original evidence; generated labels are fallible. Sharing never grants permission. Empty results do not prove absence."}),
        )
    }
}

impl ConversationRepository {
    /// How close in meaning each item `conversation` may read is to `query`: the best
    /// cosine over its evidence messages' stored vectors. An item with no comparable
    /// vector has no entry, and without an embedder, or when the query cannot be
    /// embedded in time, the map is empty.
    pub async fn knowledge_semantic_scores(
        &self,
        conversation: &str,
        query: &str,
    ) -> std::collections::HashMap<String, f32> {
        let vector = self.embed_knowledge_query(query).await;
        let Ok(mut tx) = self.db.begin_read().await else {
            return std::collections::HashMap::new();
        };
        let scores = self
            .semantic_scores_on(&mut tx, conversation, vector.as_deref())
            .await;
        let _ = tx.commit().await;
        scores
    }

    /// The query's vector; none without an embedder, or when the query cannot
    /// be embedded in time.
    async fn embed_knowledge_query(&self, query: &str) -> Option<Vec<f32>> {
        let embedder = self.memory_embedding.as_ref()?;
        let query: String = query.chars().take(2048).collect();
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            embedder.embed_query(&query),
        )
        .await
        {
            Ok(Ok(v)) => Some(v),
            _ => None,
        }
    }

    async fn semantic_scores_on(
        &self,
        conn: &mut SqliteConnection,
        conversation: &str,
        vector: Option<&[f32]>,
    ) -> std::collections::HashMap<String, f32> {
        let mut scores = std::collections::HashMap::new();
        let (Some(embedder), Some(vector)) = (&self.memory_embedding, vector) else {
            return scores;
        };
        if vector.is_empty()
            || vector.iter().any(|v| !v.is_finite())
            || vector.iter().all(|&v| v == 0.0)
        {
            return scores;
        }
        #[derive(sqlx::FromRow)]
        struct VectorRow {
            updated_at: String,
            item_id: String,
            ordinal: i64,
            embedding: Vec<u8>,
        }
        let Ok(chat_pool) = Self::chat_pool(&mut *conn, conversation).await else {
            return scores;
        };
        let readable = chat_pool.readable_by_sql();
        let Ok(values) = chat_pool.bind_values(conversation) else {
            return scores;
        };
        // Every applicable item's evidence is scored, a page at a time, each
        // page sized so its vectors stay within a fixed amount of memory.
        let page = (32 * 1024 * 1024 / (vector.len().max(1) * 4)).max(1) as i64;
        let mut stored = Vec::with_capacity(vector.len());
        let mut cursor: Option<(String, String, i64)> = None;
        loop {
            let sql = format!("SELECT i.updated_at,e.item_id,e.ordinal,v.embedding FROM conversation_memory_evidence e JOIN conversation_memory_items i ON i.id=e.item_id JOIN conversations c ON c.id=i.conversation_id JOIN conversation_messages m ON m.id=e.message_id AND m.conversation_id=i.conversation_id JOIN conversation_memory_vectors v ON v.message_id=m.id AND v.content=m.content LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id WHERE {readable} AND i.state='active' AND COALESCE(a.forgotten,0)=0 AND v.embedding_model=? AND v.dimension=? AND (? IS NULL OR i.updated_at < ? OR (i.updated_at = ? AND (e.item_id > ? OR (e.item_id = ? AND e.ordinal > ?)))) ORDER BY i.updated_at DESC, e.item_id ASC, e.ordinal ASC LIMIT ?");
            let mut rows = sqlx::query_as::<_, VectorRow>(sqlx::AssertSqlSafe(sql.as_str()));
            for value in &values {
                rows = rows.bind(value);
            }
            let cursor_ts = cursor.as_ref().map(|(ts, _, _)| ts.as_str());
            let cursor_id = cursor.as_ref().map(|(_, id, _)| id.as_str());
            let cursor_ord = cursor.as_ref().map(|(_, _, ord)| *ord);
            let rows = rows
                .bind(embedder.model_identity())
                .bind(vector.len() as i64)
                .bind(cursor_ts)
                .bind(cursor_ts)
                .bind(cursor_ts)
                .bind(cursor_id)
                .bind(cursor_id)
                .bind(cursor_ord)
                .bind(page)
                .fetch_all(&mut *conn)
                .await;
            let Ok(rows) = rows else { break };
            let read = rows.len() as i64;
            let last_key = rows
                .last()
                .map(|r| (r.updated_at.clone(), r.item_id.clone(), r.ordinal));
            for row in rows {
                if lattice_core::shared::persistence::embedding_encoding::decode_embedding_into(
                    &row.embedding,
                    &mut stored,
                )
                .is_ok()
                {
                    if let Some(score) = super::memory_semantic::cosine(vector, &stored) {
                        let previous = scores.entry(row.item_id).or_insert(0.0_f32);
                        *previous = previous.max(score);
                    }
                }
            }
            if read < page {
                break;
            }
            cursor = last_key;
        }
        scores
    }
}

impl ConversationRepository {
    pub(super) async fn suppressed_memory_ids(&self, conversation: &str) -> Result<Vec<String>> {
        let mut read = self.db.begin_read().await?;
        let ids = sqlx::query_scalar("SELECT a.item_id FROM conversation_memory_attributes a JOIN conversation_memory_items i ON i.id=a.item_id WHERE i.conversation_id=? AND (a.forgotten=1 OR julianday(a.valid_from)>julianday('now') OR julianday(a.valid_until)<=julianday('now'))")
            .bind(conversation).fetch_all(&mut *read).await?;
        read.commit().await?;
        Ok(ids)
    }
}

impl ConversationRepository {
    async fn knowledge_revisions(
        conn: &mut SqliteConnection,
        conversation: &str,
    ) -> Result<(i64, i64)> {
        Ok(sqlx::query_as("SELECT COALESCE(s.memory_revision,0),c.transcript_revision FROM conversations c LEFT JOIN conversation_memory_state s ON s.conversation_id=c.id WHERE c.id=?")
            .bind(conversation).fetch_one(&mut *conn).await?)
    }
}
