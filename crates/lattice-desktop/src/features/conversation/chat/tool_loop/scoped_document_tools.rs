//! Follow-up document tools obey the same scope as initial chat retrieval.
use crate::features::conversation::chat::focus::FocusScope;
use crate::features::conversation::chat::ports::ChatRuntime;
use lattice_core::application::contracts::search::{SearchModeDto, SearchRequestDto};
use lattice_core::application::contracts::tools::{
    AttachmentItem, DocumentResult, FunctionCall, FunctionResult, ListAttachmentsOutput,
    SearchMode, SemanticSearchInput, SemanticSearchOutput,
};
use lattice_core::shared::error::{AppError, Result};

/// Normalize LLM-supplied `date_from`/`date_to` strings on `semantic_search`
/// arguments to UTC RFC3339 (matching `FunctionExecutor::normalize_tool_arguments`),
/// so bare dates (`"2026-01-01"`), naive datetimes, and empty strings deserialize
/// cleanly into `Option<DateTime<Utc>>`.
fn normalize_semantic_search_arguments(arguments: &serde_json::Value) -> serde_json::Value {
    let mut normalized = arguments.clone();
    let Some(object) = normalized.as_object_mut() else {
        return normalized;
    };
    normalize_datetime_field(object, "date_from", false);
    normalize_datetime_field(object, "date_to", true);
    normalized
}

fn normalize_datetime_field(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    end_of_day: bool,
) {
    let Some(raw_value) = object
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .map(str::to_owned)
    else {
        return;
    };

    if raw_value.is_empty() {
        object.remove(key);
        return;
    }

    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(&raw_value) {
        object.insert(
            key.to_string(),
            serde_json::Value::String(parsed.with_timezone(&chrono::Utc).to_rfc3339()),
        );
        return;
    }

    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(&raw_value, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(&raw_value, "%Y-%m-%dT%H:%M:%S"))
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(&raw_value, "%Y-%m-%d %H:%M:%S%.f"))
    {
        let dt = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc);
        object.insert(key.to_string(), serde_json::Value::String(dt.to_rfc3339()));
        return;
    }

    if let Ok(date_only) = chrono::NaiveDate::parse_from_str(&raw_value, "%Y-%m-%d") {
        let naive = if end_of_day {
            date_only.and_hms_opt(23, 59, 59)
        } else {
            date_only.and_hms_opt(0, 0, 0)
        };
        if let Some(naive) = naive {
            let dt =
                chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(naive, chrono::Utc);
            object.insert(key.to_string(), serde_json::Value::String(dt.to_rfc3339()));
        }
    }
}

/// Tools that can reach the user's own documents, so they may only run through
/// this module's scope check; web and wiki lookups go straight to the
/// executor. A tool missing from this list would read documents with no space
/// scope, which `every_vault_tool_is_scoped` catches.
pub(super) fn reads_the_vault(name: &str) -> bool {
    matches!(
        name,
        "semantic_search" | "get_document" | "list_documents" | "list_attachments"
    )
}

pub(super) async fn execute(
    container: &dyn ChatRuntime,
    conversation_id: &str,
    focus: &FocusScope,
    call: FunctionCall,
) -> Result<FunctionResult> {
    if !reads_the_vault(&call.name) {
        return container.tools().execute(call).await;
    }
    let repository = container.chat_records();
    let (_, mut allowed) = repository
        .retrieval_document_scope(conversation_id)
        .await?
        .ok_or_else(|| {
            AppError::InvalidState("Could not resolve this conversation's document scope".into())
        })?;
    // A chat pinned to particular documents is pinned here too. Retrieval and
    // the tools the model reaches for afterwards have to agree about what this
    // turn may read, or the model recovers by searching its way straight back
    // out of the focus.
    focus.confine(&mut allowed);
    if focus.blocks_everything() {
        return Err(AppError::InvalidState(format!(
            "This chat is pinned to documents outside its space, so {}",
            focus.unavailable_reason()
        )));
    }
    if call.name == "list_attachments" {
        // Answered here rather than in the executor because this is the only
        // layer that knows which conversation is asking — and the answer is
        // meaningless without that.
        container.tools().record_call(&call.name);
        return list_attachments(container, conversation_id, &allowed).await;
    }
    if call.name == "list_documents" {
        // Browsing is a vault read like any other: unscoped, a chat in one space could
        // list another space's documents.
        let listing = container.tools().execute(call).await?;
        return Ok(confine_listing(listing, &allowed));
    }
    if call.name == "get_document" {
        let id = call
            .arguments
            .get("document_id")
            .and_then(|id| id.as_str())
            .unwrap_or("");
        ensure_allowed_document(id, &allowed)?;
        return container.tools().execute(call).await;
    }
    let normalized_args = normalize_semantic_search_arguments(&call.arguments);
    let input: SemanticSearchInput = serde_json::from_value(normalized_args)?;
    container.tools().record_call(&call.name);
    // A page of at most 50; `offset` reaches the pages after it.
    let limit = input.offset.saturating_add(input.limit.clamp(1, 50));
    let (hits, query_time_ms) = match input.search_mode {
        // The default mode, and the one the model almost always sends: searched
        // with first-pass retrieval's own branches and fusion, so a follow-up
        // search ranks this space the way the search that opened the turn did.
        SearchMode::Hybrid => {
            let start = std::time::Instant::now();
            let hits = crate::features::conversation::chat::retrieval::fused_search(
                container.library_search().as_ref(),
                &input.query,
                &allowed,
                limit,
            )
            .await?;
            (hits, start.elapsed().as_millis() as u64)
        }
        // A single branch the model asked for by name.
        SearchMode::Semantic | SearchMode::Keyword => {
            let request = SearchRequestDto {
                query: input.query.clone(),
                limit: Some(limit),
                threshold: Some(input.threshold.clamp(0.0, 1.0)),
                mode: if matches!(input.search_mode, SearchMode::Semantic) {
                    SearchModeDto::Vector
                } else {
                    SearchModeDto::BM25
                },
            };
            let response = container
                .library_search()
                // `allowed` is the space plus the chat's attachments; a membership
                // filter as well would hide the attachments from keyword search.
                .execute_scoped(request, None, Some(&allowed))
                .await?;
            (response.results, response.query_time_ms)
        }
    };
    // Only the hit documents: this runs several times a turn, and the library
    // can be thousands of rows.
    let hit_ids: Vec<String> = hits
        .iter()
        .filter_map(|hit| hit.document_id.clone())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    let documents: std::collections::HashMap<String, _> = container
        .document_repository()
        .find_metadata_by_ids(&hit_ids)
        .await?
        .into_iter()
        .map(|doc| (doc.id().as_str().to_owned(), doc))
        .collect();
    let next_offset = (hits.len() >= limit).then_some(limit);
    let mut results = Vec::new();
    for result in hits.into_iter().skip(input.offset) {
        let Some(doc) = result
            .document_id
            .as_deref()
            .and_then(|id| documents.get(id))
        else {
            continue;
        };
        if !allowed.contains(doc.id().as_str()) {
            continue;
        }
        if input.file_types.as_ref().is_some_and(|types| {
            !types.iter().any(|ext| {
                doc.file_extension()
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(ext.trim_start_matches('.')))
            })
        }) {
            continue;
        }
        if input
            .date_from
            .as_ref()
            .is_some_and(|date| doc.modified_at() < date)
            || input
                .date_to
                .as_ref()
                .is_some_and(|date| doc.modified_at() > date)
        {
            continue;
        }
        results.push(DocumentResult {
            document_id: doc.id().as_str().into(),
            filename: doc.file_name().into(),
            file_path: doc.file_path().display().to_string(),
            mime_type: doc.mime_type().into(),
            score: result.score,
            snippet: result.content,
            chunk_index: result.position,
            chunk_id: Some(result.id),
            modified_at: *doc.modified_at(),
            size_bytes: doc.size_bytes(),
        });
    }
    let output = SemanticSearchOutput {
        total_found: results.len(),
        results,
        documents: vec![],
        search_time_ms: query_time_ms as f64,
        query: input.query,
        next_offset,
    };
    Ok(FunctionResult::success(serde_json::to_value(output)?))
}

/// The files attached to this conversation, oldest first, by id so the model
/// can read one whole with `get_document`. Confined by `allowed` like every
/// vault read; a document whose text never extracted is not offered.
async fn list_attachments(
    container: &dyn ChatRuntime,
    conversation_id: &str,
    allowed: &std::collections::HashSet<String>,
) -> Result<FunctionResult> {
    let owned = container
        .document_scope()
        .documents_owned_by_conversation(conversation_id)
        .await?;

    let owned: Vec<_> = owned
        .into_iter()
        .filter(|id| allowed.contains(id))
        .collect();
    let mut documents: std::collections::HashMap<_, _> = container
        .document_repository()
        .find_metadata_by_ids(&owned)
        .await?
        .into_iter()
        .map(|document| (document.id().as_str().to_owned(), document))
        .collect();
    let mut attachments = Vec::new();
    for document_id in owned {
        let Some(document) = documents.remove(&document_id) else {
            continue;
        };
        attachments.push(AttachmentItem {
            document_id,
            filename: document.file_name().into(),
            extension: document.file_extension().unwrap_or_default().into(),
            size_bytes: document.size_bytes(),
            word_count: document.word_count(),
            indexed_at: *document.indexed_at(),
        });
    }

    let output = ListAttachmentsOutput {
        total: attachments.len(),
        attachments,
    };
    tracing::debug!(
        conversation_id,
        total = output.total,
        "Listed this conversation's attachments for the model"
    );
    Ok(FunctionResult::success(serde_json::to_value(output)?))
}

/// Drops documents outside the conversation's scope from a `list_documents`
/// result and restates the counts. The tool paginates first, so `total` is what
/// the caller can reach on this page: under-reporting is safe, the alternative
/// leaks the size of a library the chat cannot see.
fn confine_listing(
    mut listing: FunctionResult,
    allowed: &std::collections::HashSet<String>,
) -> FunctionResult {
    let Some(data) = listing.data.as_mut() else {
        return listing;
    };
    let Some(documents) = data.get_mut("documents").and_then(|d| d.as_array_mut()) else {
        return listing;
    };
    documents.retain(|document| {
        document
            .get("document_id")
            .and_then(|id| id.as_str())
            .is_some_and(|id| allowed.contains(id))
    });
    let visible = documents.len();
    if let Some(object) = data.as_object_mut() {
        object.insert("total".into(), serde_json::json!(visible));
    }
    listing
}

fn ensure_allowed_document(id: &str, allowed: &std::collections::HashSet<String>) -> Result<()> {
    if allowed.contains(id) {
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "That document is outside this conversation's space".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn document_read_cannot_widen_conversation_scope() {
        let allowed = std::collections::HashSet::from(["a".into()]);
        assert!(ensure_allowed_document("a", &allowed).is_ok());
        assert!(ensure_allowed_document("b", &allowed).is_err());
        assert!(ensure_allowed_document("", &allowed).is_err());
        assert!(ensure_allowed_document("a", &Default::default()).is_err());
    }

    /// A tripwire, not a behaviour test. Any new tool in the registry has to be
    /// classified deliberately: either it reaches the vault and must be scoped
    /// here, or it does not and belongs on this list. Adding one without that
    /// decision is how a scope leak gets reintroduced.
    #[test]
    fn every_vault_tool_is_scoped() {
        use crate::features::function_calling::trait_def::FunctionRegistryTrait;

        let registry =
            crate::features::function_calling::registry::init_function_registry().unwrap();
        let mut names: Vec<String> = registry
            .list_tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        names.sort();

        assert_eq!(
            names,
            [
                "fetch_url_content",
                "find_image",
                "find_sources",
                "follow_links",
                "get_document",
                "list_attachments",
                "list_documents",
                "read_more",
                "semantic_search",
                "web_search",
                "wiki_search",
                "wiki_summary",
            ],
            "a tool was added or removed: decide whether it reads the vault, \
             then update `reads_the_vault` and this list together"
        );

        for name in [
            "semantic_search",
            "get_document",
            "list_documents",
            "list_attachments",
        ] {
            assert!(
                reads_the_vault(name),
                "{name} must run through the scope check"
            );
        }
        for name in [
            "web_search",
            "find_sources",
            "fetch_url_content",
            "follow_links",
            "find_image",
            "wiki_search",
            "wiki_summary",
            // Runs as the tool whose read it carries on, under that tool's name.
            "read_more",
        ] {
            assert!(!reads_the_vault(name), "{name} does not touch the vault");
        }
    }

    fn listing(ids: &[&str]) -> FunctionResult {
        FunctionResult::success(serde_json::json!({
            "documents": ids
                .iter()
                .map(|id| serde_json::json!({
                    "document_id": id,
                    "filename": format!("{id}.pdf"),
                }))
                .collect::<Vec<_>>(),
            "total": ids.len(),
            "limit": 20,
            "offset": 0,
            "has_more": false,
        }))
    }

    fn ids_in(result: &FunctionResult) -> Vec<String> {
        result.data.as_ref().unwrap()["documents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["document_id"].as_str().unwrap().to_string())
            .collect()
    }

    /// Browsing must not reveal that another space's documents exist: filenames
    /// and paths are content too.
    #[test]
    fn browsing_cannot_see_documents_outside_the_scope() {
        let allowed = std::collections::HashSet::from(["mine".to_string()]);

        let confined = confine_listing(listing(&["mine", "theirs"]), &allowed);

        assert_eq!(ids_in(&confined), ["mine"]);
        assert_eq!(confined.data.as_ref().unwrap()["total"], 1);
    }

    #[test]
    fn an_empty_scope_hides_every_document() {
        let confined = confine_listing(listing(&["a", "b"]), &Default::default());

        assert!(ids_in(&confined).is_empty());
        assert_eq!(confined.data.as_ref().unwrap()["total"], 0);
    }

    #[test]
    fn bare_dates_and_empty_date_filters_normalize_for_semantic_search() {
        let normalized = normalize_semantic_search_arguments(&serde_json::json!({
            "query": "architecture",
            "date_from": "2026-01-01",
            "date_to": ""
        }));
        let parsed: SemanticSearchInput = serde_json::from_value(normalized).unwrap();
        assert_eq!(
            parsed.date_from.unwrap().to_rfc3339(),
            "2026-01-01T00:00:00+00:00"
        );
        assert!(parsed.date_to.is_none());

        let normalized_end = normalize_semantic_search_arguments(&serde_json::json!({
            "query": "architecture",
            "date_to": "2026-01-31"
        }));
        let parsed_end: SemanticSearchInput = serde_json::from_value(normalized_end).unwrap();
        assert_eq!(
            parsed_end.date_to.unwrap().to_rfc3339(),
            "2026-01-31T23:59:59+00:00"
        );
    }

    /// A result shaped differently — an error, or a future schema change — must
    /// pass through rather than be silently emptied or panic.
    #[test]
    fn a_result_without_a_document_list_is_left_alone() {
        let allowed = std::collections::HashSet::from(["mine".to_string()]);
        let failure = FunctionResult::error("boom", "no listing");

        let confined = confine_listing(failure, &allowed);

        assert!(!confined.success);
    }
}
