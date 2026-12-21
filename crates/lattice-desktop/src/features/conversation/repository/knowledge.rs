//! Scope, explicit user memory edits and time metadata on the same ledger.
use super::memory_pool::SHARED_KINDS;
use super::ConversationRepository;
use crate::features::conversation::knowledge_dto::{
    KnowledgeItemDto, KnowledgeRequestDto, KnowledgeResponseDto,
};
use crate::features::conversation::memory_dto::MemoryEvidenceDto;
use lattice_core::application::ports::conversation_memory::SHARED_RELEVANCE_FLOOR;
use lattice_core::domain::conversation::memory::compute_digest;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::stored_references::text_without_references;
use lattice_core::shared::text::informative_terms;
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
        use lattice_core::domain::knowledge_command::KnowledgeCommand;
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
            KnowledgeCommand::Remember { .. }
            | KnowledgeCommand::Correct { .. }
            | KnowledgeCommand::SetScope { .. }
            | KnowledgeCommand::Forget { .. }
            | KnowledgeCommand::Verify { .. }
            | KnowledgeCommand::SetDates { .. } => self.change_knowledge(request).await,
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
            "SELECT i.id,i.conversation_id,c.title AS conversation_title,i.label,i.kind,i.state,COALESCE(a.scope_kind,CASE WHEN i.kind IN ({SHARED_KINDS}) THEN ? ELSE 'conversation' END) AS scope,i.created_at AS learned_at,a.valid_from,a.valid_until,a.verified_at,COALESCE(a.forgotten,0) AS forgotten,i.superseded_by FROM conversation_memory_items i JOIN conversations c ON c.id=i.conversation_id LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id LEFT JOIN conversation_memory_state s ON s.conversation_id=i.conversation_id WHERE {} AND (?=0 OR (i.state='active' AND COALESCE(a.forgotten,0)=0 AND s.validity='ready' AND s.schema_version=1 AND (a.valid_from IS NULL OR julianday(a.valid_from)<=julianday('now')) AND (a.valid_until IS NULL OR julianday(a.valid_until)>julianday('now')))) ORDER BY i.created_at DESC,i.id LIMIT ? OFFSET ?",
            chat_pool.readable_by_sql(),
        );
        let mut rows = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(chat_pool.default_scope());
        for value in chat_pool.bind_values(conversation)? {
            rows = rows.bind(value);
        }
        let rows = rows
            .bind(for_prompt)
            .bind(page_size as i64 + 1)
            .bind(offset.max(0))
            .fetch_all(&mut *conn)
            .await?;
        let has_more = rows.len() > page_size;
        let item_ids: Vec<_> = rows.iter().take(page_size).map(|row| &row.id).collect();
        #[derive(sqlx::FromRow)]
        struct Evidence {
            item_id: String,
            message_id: String,
            sequence: i64,
            role: String,
            purpose: String,
            start_byte: i64,
            end_byte: i64,
            content_digest: String,
        }
        let evidence = if item_ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as::<_, Evidence>(
            "SELECT e.item_id,e.message_id,e.sequence,e.role,e.purpose,e.start_byte,e.end_byte,e.content_digest
             FROM conversation_memory_evidence e
             JOIN conversation_memory_items i ON i.id=e.item_id
             JOIN conversation_messages m ON m.id=e.message_id AND m.conversation_id=i.conversation_id
             WHERE e.item_id IN (SELECT value FROM json_each(?)) ORDER BY e.item_id,e.ordinal",
        )
        .bind(serde_json::to_string(&item_ids)?)
        .fetch_all(&mut *conn)
        .await?
        };
        // Read each source message once. Joining its full body onto every
        // evidence span would multiply both I/O and memory for shared sources.
        let message_ids: std::collections::HashSet<_> =
            evidence.iter().map(|e| &e.message_id).collect();
        let messages: Vec<(String, String, Option<String>)> = if message_ids.is_empty() {
            Vec::new()
        } else {
            sqlx::query_as(
            "SELECT id,content,metadata FROM conversation_messages WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&message_ids)?)
        .fetch_all(&mut *conn).await?
        };
        let messages: HashMap<_, _> = messages
            .into_iter()
            .map(|(id, content, metadata)| {
                let text = text_without_references(&content, metadata.as_deref()).into_owned();
                let digest = compute_digest(&text);
                (id, (text, digest))
            })
            .collect();
        let mut evidence_by_item: HashMap<String, Vec<MemoryEvidenceDto>> = HashMap::new();
        for e in evidence {
            let text = messages
                .get(&e.message_id)
                .filter(|(_, digest)| *digest == e.content_digest)
                .and_then(|(content, _)| content.get(e.start_byte as usize..e.end_byte as usize))
                .map(str::to_owned);
            evidence_by_item
                .entry(e.item_id)
                .or_default()
                .push(MemoryEvidenceDto {
                    message_id: e.message_id,
                    sequence: e.sequence,
                    role: e.role,
                    purpose: e.purpose,
                    start_byte: e.start_byte as u32,
                    end_byte: e.end_byte as u32,
                    text,
                });
        }
        let mut items = Vec::new();
        for row in rows.into_iter().take(page_size) {
            let evidence = evidence_by_item.remove(&row.id).unwrap_or_default();
            if for_prompt && (evidence.is_empty() || evidence.iter().any(|e| e.text.is_none())) {
                continue;
            }
            let reason: String = if row.conversation_id == conversation {
                "Saved in this conversation".into()
            } else if row.scope == "personal" {
                "Explicitly shared with all conversations".into()
            } else {
                format!("Shared with this {}", chat_pool.kind.name())
            };
            items.push(KnowledgeItemDto {
                id: row.id,
                conversation_id: row.conversation_id,
                conversation_title: row.conversation_title,
                label: row.label,
                kind: row.kind,
                state: row.state,
                scope: row.scope,
                learned_at: row.learned_at,
                valid_from: row.valid_from,
                valid_until: row.valid_until,
                verified_at: row.verified_at,
                forgotten: row.forgotten,
                superseded_by: row.superseded_by,
                evidence,
                availability_reason: reason,
            });
        }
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

    async fn change_knowledge(&self, r: &KnowledgeRequestDto) -> Result<KnowledgeResponseDto> {
        if r.scope
            .as_deref()
            .is_some_and(|scope| !["conversation", "pool", "personal"].contains(&scope))
        {
            return Err(AppError::InvalidInput("Unknown memory scope".into()));
        }
        let valid_from = timestamp(r.valid_from.as_deref())?;
        let valid_until = timestamp(r.valid_until.as_deref())?;
        if let (Some(a), Some(b)) = (&valid_from, &valid_until) {
            if a >= b {
                return Err(AppError::InvalidInput(
                    "Valid until must follow valid from".into(),
                ));
            }
        }
        let mut tx = self.db.begin_write().await?;
        let chat_pool = Self::chat_pool(&mut tx, &r.conversation_id).await?;
        let mut source = r.conversation_id.clone();
        let (scope_kind, scope_key) = match r.scope.as_deref() {
            Some("pool") => (Some(chat_pool.kind.name()), Some(chat_pool.key.as_str())),
            scope => (scope, None),
        };
        let target = if r.action == "remember" {
            None
        } else {
            let id = r
                .item_id
                .as_deref()
                .ok_or_else(|| AppError::InvalidInput("Memory item is required".into()))?;
            // A correction or a forget reaches a shared item from any chat that
            // can read it. Its sharing, dates and check stay with its source.
            let across_chats = ["correct", "forget"].contains(&r.action.as_str());
            let reach = if across_chats {
                chat_pool.readable_by_sql()
            } else {
                "i.conversation_id=?".to_owned()
            };
            let sql = format!(
                "SELECT i.conversation_id FROM conversation_memory_items i JOIN conversations c ON c.id=i.conversation_id LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id WHERE i.id=? AND i.state='active' AND {reach}"
            );
            let mut owner =
                sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.as_str())).bind(id);
            if across_chats {
                for value in chat_pool.bind_values(&r.conversation_id)? {
                    owner = owner.bind(value);
                }
            } else {
                owner = owner.bind(&r.conversation_id);
            }
            let owner = owner.fetch_optional(&mut *tx).await?.ok_or_else(|| {
                AppError::NotFound("Open the source conversation to change this memory".into())
            })?;
            source = owner;
            Some(id.to_owned())
        };
        let now = chrono::Utc::now().to_rfc3339();
        let mut changed = target.clone();
        if r.action == "remember" || r.action == "correct" {
            let max_chars = lattice_core::shared::constants::MAX_CHAT_MESSAGE_CHARS;
            let text = r
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty() && (s.len() <= max_chars || s.chars().count() <= max_chars)
                })
                .ok_or_else(|| {
                    AppError::InvalidInput(format!(
                        "Memory must contain between 1 and {max_chars} characters of text"
                    ))
                })?;
            let sequence = Self::allocate_sequence(&mut tx, &r.conversation_id).await?;
            let message = uuid::Uuid::new_v4().to_string();
            let id = uuid::Uuid::new_v4().to_string();
            changed = Some(id.clone());
            let digest = compute_digest(text);
            let tokens = i64::try_from(
                lattice_core::application::ports::llm_port::estimate_tokens(text),
            )
            .unwrap_or(i64::MAX);
            sqlx::query("INSERT INTO conversation_messages(id,conversation_id,role,content,tokens,status,sequence,content_digest,metadata) VALUES (?,?,'user',?,?,'completed',?,?, '{\"memoryNote\":true}')")
                .bind(&message).bind(&r.conversation_id).bind(text).bind(tokens).bind(sequence).bind(&digest).execute(&mut *tx).await?;
            sqlx::query("UPDATE conversations SET message_count=message_count+1,total_tokens=total_tokens+?,updated_at=? WHERE id=?").bind(tokens).bind(&now).bind(&r.conversation_id).execute(&mut *tx).await?;
            let kind: String = if let Some(target) = &target {
                sqlx::query_scalar("SELECT kind FROM conversation_memory_items WHERE id=?")
                    .bind(target)
                    .fetch_one(&mut *tx)
                    .await?
            } else {
                let kind = r.kind.as_deref().unwrap_or("user_fact");
                if ![
                    "user_fact",
                    "preference",
                    "constraint",
                    "goal",
                    "decision",
                    "open_question",
                ]
                .contains(&kind)
                {
                    return Err(AppError::InvalidInput("Choose a user memory kind".into()));
                }
                kind.into()
            };
            sqlx::query("INSERT INTO conversation_memory_items(id,conversation_id,kind,label,created_at_sequence,changed_at_sequence,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?)")
                .bind(&id).bind(&r.conversation_id).bind(kind).bind(text).bind(sequence).bind(sequence).bind(&now).bind(&now).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO conversation_memory_evidence(item_id,ordinal,message_id,sequence,role,start_byte,end_byte,content_digest,purpose) VALUES (?,0,?,?,'user',0,?,?,'assertion')")
                .bind(&id).bind(&message).bind(sequence).bind(text.len() as i64).bind(digest).execute(&mut *tx).await?;
            if let Some(target) = &target {
                sqlx::query("UPDATE conversation_memory_items SET state='superseded',superseded_by=?,changed_at_sequence=?,revision=revision+1,updated_at=? WHERE id=? AND state='active'").bind(&id).bind(sequence).bind(&now).bind(target).execute(&mut *tx).await?;
            }
            sqlx::query("INSERT INTO conversation_memory_attributes(item_id,scope_kind,scope_key,valid_from,valid_until,verified_at) VALUES (?,?,?,?,?,?) ON CONFLICT(item_id) DO UPDATE SET scope_kind=CASE WHEN ? THEN excluded.scope_kind ELSE scope_kind END,scope_key=CASE WHEN ? THEN excluded.scope_key ELSE scope_key END,valid_from=excluded.valid_from,valid_until=excluded.valid_until,verified_at=excluded.verified_at")
                .bind(&id).bind(scope_kind).bind(scope_key).bind(valid_from).bind(valid_until).bind(None::<&str>).bind(r.scope.is_some()).bind(r.scope.is_some()).execute(&mut *tx).await?;
        } else {
            let id = target
                .as_deref()
                .ok_or_else(|| AppError::InvalidInput("Missing memory".into()))?;
            sqlx::query("INSERT OR IGNORE INTO conversation_memory_attributes(item_id) VALUES (?)")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            match r.action.as_str() {
                "scope" => {
                    sqlx::query("UPDATE conversation_memory_attributes SET scope_kind=?,scope_key=? WHERE item_id=?").bind(scope_kind).bind(scope_key).bind(id).execute(&mut *tx).await?;
                }
                "dates" => {
                    sqlx::query("UPDATE conversation_memory_attributes SET valid_from=?,valid_until=? WHERE item_id=?").bind(valid_from).bind(valid_until).bind(id).execute(&mut *tx).await?;
                }
                "verify" => {
                    sqlx::query(
                        "UPDATE conversation_memory_attributes SET verified_at=? WHERE item_id=?",
                    )
                    .bind(&now)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                }
                "forget" => {
                    sqlx::query("UPDATE conversation_memory_items SET state='resolved',revision=revision+1,updated_at=? WHERE id=?")
                        .bind(&now).bind(id).execute(&mut *tx).await?;
                    sqlx::query("INSERT OR IGNORE INTO conversation_memory_suppressions(message_id,start_byte,end_byte,content_digest) SELECT message_id,start_byte,end_byte,content_digest FROM conversation_memory_evidence WHERE item_id=? AND purpose='assertion'")
                        .bind(id).execute(&mut *tx).await?;
                    sqlx::query("UPDATE conversation_memory_attributes SET forgotten=1,scope_kind='conversation',scope_key=NULL WHERE item_id=?").bind(id).execute(&mut *tx).await?;
                }
                _ => return Err(AppError::InvalidInput("Unknown memory action".into())),
            }
        }
        let affected: Vec<&str> = target
            .iter()
            .chain(changed.iter())
            .map(String::as_str)
            .collect();
        let touched = std::collections::BTreeSet::from([&r.conversation_id, &source]);
        for conversation in touched {
            // Invalidate in-flight model commits. A user's edit cannot be overwritten
            // by a patch extracted before the edit. The original watermark stays put.
            sqlx::query("INSERT INTO conversation_memory_state(conversation_id,memory_revision) VALUES (?,1) ON CONFLICT(conversation_id) DO UPDATE SET memory_revision=memory_revision+1,updated_at=CURRENT_TIMESTAMP")
                .bind(conversation).execute(&mut *tx).await?;
            // An old prose summary can contain a corrected/forgotten value. It is
            // regenerated by consolidation, never served as current after an edit.
            if ["correct", "forget"].contains(&r.action.as_str()) {
                sqlx::query("DELETE FROM conversation_summaries WHERE conversation_id=?")
                    .bind(conversation)
                    .execute(&mut *tx)
                    .await?;
            } else {
                sqlx::query("UPDATE conversation_summaries SET memory_revision=(SELECT memory_revision FROM conversation_memory_state WHERE conversation_id=?) WHERE conversation_id=?").bind(conversation).bind(conversation).execute(&mut *tx).await?;
            }
            sqlx::query("INSERT INTO conversation_memory_events(id,conversation_id,operation_id,memory_revision,operation,item_ids) SELECT ?,?,?,memory_revision,?,? FROM conversation_memory_state WHERE conversation_id=?")
                .bind(uuid::Uuid::new_v4().to_string()).bind(conversation).bind(uuid::Uuid::new_v4().to_string()).bind(format!("user_{}",r.action)).bind(serde_json::to_string(&affected)?).bind(conversation).execute(&mut *tx).await?;
        }
        let response =
            Self::list_knowledge_on(&mut tx, &r.conversation_id, r.offset.unwrap_or(0), false)
                .await?;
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
        let mut applicable = Vec::new();
        let mut offset = 0;
        loop {
            let page = Self::list_knowledge_on(&mut tx, conversation, offset, true).await?;
            applicable.extend(page.items);
            if !page.has_more {
                break;
            }
            offset += PROMPT_PAGE as i64;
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
        let semantic = self
            .semantic_scores_on(&mut tx, conversation, vector.as_deref())
            .await;
        let mut ranked = Vec::new();
        let mut offset = 0;
        loop {
            let page = Self::list_knowledge_on(&mut tx, conversation, offset, true).await?;
            for item in page.items {
                if item.conversation_id == conversation {
                    continue;
                }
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
            if !page.has_more {
                break;
            }
            offset += PROMPT_PAGE as i64;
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
    pub(in crate::features::conversation::repository) async fn search_knowledge(
        &self,
        conversation: &str,
        query: &str,
        history: bool,
        max_bytes: usize,
    ) -> Result<serde_json::Value> {
        let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut ranked = Vec::new();
        let mut ready_conversations: std::collections::HashMap<String, bool> =
            std::collections::HashMap::new();
        let now = chrono::Utc::now();
        let active_at = |date: &Option<String>, before: bool| {
            date.as_ref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .is_none_or(|d| if before { d <= now } else { d > now })
        };
        let mut tx = self.db.begin_read().await?;
        let mut offset = 0i64;
        loop {
            let response = Self::list_knowledge_on(&mut tx, conversation, offset, false).await?;
            let has_more = response.has_more;
            for item in response.items {
                if item.forgotten
                    || item.evidence.is_empty()
                    || item.evidence.iter().any(|e| e.text.is_none())
                {
                    continue;
                }
                let is_ready = if let Some(&cached) = ready_conversations.get(&item.conversation_id)
                {
                    cached
                } else {
                    let state = Self::load_memory_state_tx(&mut tx, &item.conversation_id).await?;
                    let ok = state.is_schema_supported()
                        && state.validity
                            == lattice_core::domain::conversation::memory::MemoryValidity::Ready;
                    ready_conversations.insert(item.conversation_id.clone(), ok);
                    ok
                };
                if !is_ready {
                    continue;
                }
                if !history
                    && (item.state != "active"
                        || !active_at(&item.valid_from, true)
                        || !active_at(&item.valid_until, false))
                {
                    continue;
                }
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
            if !has_more {
                break;
            }
            offset += 50;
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
            item_id: String,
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
        let mut offset = 0i64;
        loop {
            let sql = format!("SELECT e.item_id,v.embedding FROM conversation_memory_evidence e JOIN conversation_memory_items i ON i.id=e.item_id JOIN conversations c ON c.id=i.conversation_id JOIN conversation_messages m ON m.id=e.message_id AND m.conversation_id=i.conversation_id JOIN conversation_memory_vectors v ON v.message_id=m.id AND v.content=m.content LEFT JOIN conversation_memory_attributes a ON a.item_id=i.id WHERE {readable} AND i.state='active' AND COALESCE(a.forgotten,0)=0 AND v.embedding_model=? AND v.dimension=? ORDER BY i.updated_at DESC, e.item_id, e.ordinal LIMIT ? OFFSET ?");
            let mut rows = sqlx::query_as::<_, VectorRow>(sqlx::AssertSqlSafe(sql.as_str()));
            for value in &values {
                rows = rows.bind(value);
            }
            let rows = rows
                .bind(embedder.model_identity())
                .bind(vector.len() as i64)
                .bind(page)
                .bind(offset)
                .fetch_all(&mut *conn)
                .await;
            let Ok(rows) = rows else { break };
            let read = rows.len() as i64;
            for row in rows {
                if lattice_core::shared::persistence::embedding_encoding::decode_embedding_into(
                    &row.embedding,
                    &mut stored,
                )
                .is_ok()
                {
                    if let Some(score) =
                        super::memory_semantic::cosine_finite_query(vector, &stored)
                    {
                        let previous = scores.entry(row.item_id).or_insert(0.0_f32);
                        *previous = previous.max(score);
                    }
                }
            }
            if read < page {
                break;
            }
            offset += read;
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
