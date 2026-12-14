//! The search implementations behind the commands: fast, semantic, hybrid, full and similar-document.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use crate::features::search::query_cache::{CachedSearchResult, QueryCacheKey};
use crate::interfaces::di::container::Container;
use lattice_core::application::contracts::search::{
    CacheStatsDto, EnhancedSearchResponse, SearchOptions, SearchRequestDto, SearchResponseDto,
    SearchResultDto,
};
use lattice_core::application::ports::DocumentRepository;
use lattice_core::shared::error::AppError;

use super::enrichment::{enrich_hybrid_results, enrich_vector_results, LibraryMode};

/// Parsed representation of `SearchOptions.filter`.
#[derive(Debug, Default)]
pub(super) struct ParsedSearchFilter {
    pub space_id: Option<String>,
    pub tags: Vec<String>,
    pub document_id: Option<String>,
    pub metadata: HashMap<String, String>,
}

impl ParsedSearchFilter {
    pub(super) fn from_options(raw: Option<&HashMap<String, String>>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        let mut parsed = Self::default();
        for (raw_key, raw_val) in raw {
            let key = raw_key.trim();
            let val = raw_val.trim();
            if key.is_empty() || val.is_empty() {
                continue;
            }
            match key {
                "space_id" | "spaceId" => parsed.space_id = Some(val.to_string()),
                "document_id" | "documentId" => parsed.document_id = Some(val.to_string()),
                "tag" | "tags" => {
                    for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        parsed.tags.push(item.to_string());
                    }
                }
                _ => {
                    parsed.metadata.insert(key.to_string(), val.to_string());
                }
            }
        }
        parsed
    }

    #[cfg(test)]
    pub(super) fn is_active(&self) -> bool {
        self.space_id.is_some()
            || !self.tags.is_empty()
            || self.document_id.is_some()
            || !self.metadata.is_empty()
    }
}

fn intersect_allowlist(current: &mut Option<HashSet<String>>, next: HashSet<String>) {
    match current {
        Some(existing) => existing.retain(|id| next.contains(id)),
        None => *current = Some(next),
    }
}

pub(super) fn matches_metadata_filter(
    result: &SearchResultDto,
    metadata_filter: &HashMap<String, String>,
    allowed_document_ids: Option<&HashSet<String>>,
) -> bool {
    if let Some(allowed) = allowed_document_ids {
        let Some(doc_id) = result.document_id.as_deref() else {
            return false;
        };
        if !allowed.contains(doc_id) {
            return false;
        }
    }

    metadata_filter
        .iter()
        .all(|(key, expected)| matches_single_metadata_entry(result, key, expected))
}

fn matches_single_metadata_entry(result: &SearchResultDto, key: &str, expected: &str) -> bool {
    match key {
        "id" | "chunk_id" | "chunkId" => result.id == expected,
        "title" | "filename" | "file_name" | "fileName" => {
            result.title.eq_ignore_ascii_case(expected)
                || result
                    .metadata
                    .get("filename")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(expected))
        }
        "path" | "file_path" | "filePath" => {
            result.path.as_deref() == Some(expected)
                || result.metadata.get("path").and_then(|v| v.as_str()) == Some(expected)
        }
        "path_prefix" | "pathPrefix" => result
            .path
            .as_deref()
            .or_else(|| result.metadata.get("path").and_then(|v| v.as_str()))
            .is_some_and(|p| p.starts_with(expected)),
        "file_type" | "fileType" | "mime_type" | "mimeType" | "extension" => {
            let expected_ext = expected.trim_start_matches('.');
            let meta_match = result
                .metadata
                .get("file_type")
                .or_else(|| result.metadata.get("mime_type"))
                .and_then(|v| v.as_str())
                .is_some_and(|actual| {
                    actual.eq_ignore_ascii_case(expected)
                        || actual
                            .trim_start_matches('.')
                            .eq_ignore_ascii_case(expected_ext)
                });
            if meta_match {
                return true;
            }
            result
                .path
                .as_deref()
                .or(Some(result.title.as_str()))
                .and_then(|p| Path::new(p).extension())
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(expected_ext))
        }
        _ => match result.metadata.get(key) {
            Some(serde_json::Value::String(actual)) => actual.eq_ignore_ascii_case(expected),
            Some(serde_json::Value::Number(num)) => num.to_string() == expected,
            Some(serde_json::Value::Bool(flag)) => flag.to_string().eq_ignore_ascii_case(expected),
            Some(serde_json::Value::Array(items)) => items.iter().any(|item| {
                item.as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(expected))
            }),
            _ => false,
        },
    }
}

/// Iteratively widens `fetch_limit` (`limit * 4 -> limit * 16 -> limit * 64 -> ...`)
/// whenever post-retrieval filtering is active, unfiltered candidates saturate
/// `fetch_limit`, and fewer than `limit` matching results have been collected.
pub(super) async fn collect_filtered_search_results<F, Fut>(
    limit: usize,
    needs_post_filter: bool,
    metadata_filter: &HashMap<String, String>,
    allowed_document_ids: Option<&HashSet<String>>,
    mut fetch_batch: F,
) -> Result<Vec<SearchResultDto>, AppError>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<(usize, Vec<SearchResultDto>), AppError>>,
{
    if limit == 0 {
        return Ok(Vec::new());
    }
    if !needs_post_filter {
        let (_, mut results) = fetch_batch(limit).await?;
        results.truncate(limit);
        return Ok(results);
    }

    let mut fetch_limit = limit.saturating_mul(4);
    let mut prev_raw_count: Option<usize> = None;

    loop {
        let (raw_count, enriched) = fetch_batch(fetch_limit).await?;
        let mut filtered: Vec<SearchResultDto> = enriched
            .into_iter()
            .filter(|r| matches_metadata_filter(r, metadata_filter, allowed_document_ids))
            .collect();

        let saturated = raw_count >= fetch_limit;
        let made_progress = prev_raw_count != Some(raw_count);
        if filtered.len() >= limit || !saturated || !made_progress || fetch_limit == usize::MAX {
            filtered.truncate(limit);
            return Ok(filtered);
        }

        prev_raw_count = Some(raw_count);
        let next_limit = fetch_limit.saturating_mul(4);
        if next_limit <= fetch_limit {
            filtered.truncate(limit);
            return Ok(filtered);
        }
        fetch_limit = next_limit;
    }
}

/// Implementation: Fast lightweight search returning minimal data (IDs and scores only).
///
/// This is the business logic implementation that performs the actual search.
/// It is separated from the Tauri command handler for better testability and
/// adherence to clean architecture principles.
///
/// # Architecture Note
///
/// This function contains the core business logic and returns ApiResult<T>.
/// The Tauri command handler `search_fast` below turns it into the command's
/// `Result` with `ApiResult::into_result`.
#[tracing::instrument(skip(container), fields(query = %query, limit = limit))]
pub(super) async fn search_fast_impl(
    container: &Container,
    query: String,
    limit: usize,
) -> lattice_core::shared::ipc::ApiResult<Vec<(String, f32)>> {
    use lattice_core::shared::ipc::{ApiResult, ErrorCode};

    // Input validation
    if let Err(e) = container
        .security_context()
        .input_validator()
        .validate_search_query(&query)
    {
        return ApiResult::error(ErrorCode::InvalidInput, e.to_string());
    }

    let embedding_service = match container.get_or_load_embedding().await {
        Ok(service) => service,
        Err(e) => {
            return ApiResult::error_with_details(
                ErrorCode::ModelNotLoaded,
                "Failed to load embedding model",
                e.to_string(),
            );
        }
    };

    let query_embedding = match embedding_service.embed_query(&query).await {
        Ok(embedding) => embedding,
        Err(e) => {
            return ApiResult::error(ErrorCode::EmbeddingError, e.to_string());
        }
    };

    // Perform vector search
    let search_service = container.search_service();
    let results = match search_service.search(&query_embedding, limit) {
        Ok(results) => results,
        Err(e) => {
            return ApiResult::error(ErrorCode::ProcessingError, e.to_string());
        }
    };

    // Transform results to tuples
    let result: Vec<(String, f32)> = results.into_iter().map(|r| (r.id, r.score)).collect();

    ApiResult::success(result)
}

/// Pure semantic search using vector similarity (DDD use case)
///
/// Executes semantic search using embedding-based similarity without keyword matching.
/// This is the DDD-aligned version that delegates to a dedicated use case for business
/// logic encapsulation and testability.
///
/// # Errors
///
/// * `AppError::InvalidInput` - Query validation failed
/// * `AppError::Other` - Use case execution failed
///
/// # Security
///
/// - **Input Validation**: Sanitizes query
///
/// # Comparison with Other Search Commands
///
/// - **vs search_documents**: DDD-aligned, no caching, pure semantic
/// - **vs search_fast**: Returns enriched results (not just IDs)
/// - **vs hybrid_search**: Pure vector similarity (no BM25)
#[tracing::instrument(skip(container), fields(query = %request.query))]
pub async fn semantic_search_impl(
    container: &Container,
    request: SearchRequestDto,
) -> lattice_core::shared::ipc::ApiResult<SearchResponseDto> {
    use lattice_core::shared::ipc::{ApiResult, ErrorCode};

    // Input validation
    if let Err(e) = container
        .security_context()
        .input_validator()
        .validate_search_query(&request.query)
    {
        return ApiResult::error(ErrorCode::InvalidInput, e.to_string());
    }

    let use_case = container.semantic_search_use_case();
    let response = match use_case.execute(request).await {
        Ok(response) => response,
        Err(e) => {
            return ApiResult::error(ErrorCode::ProcessingError, e.to_string());
        }
    };

    ApiResult::success(response)
}

/// Hybrid search combining vector similarity and BM25 keyword matching
///
/// Executes hybrid search that combines embedding-based semantic similarity with
/// traditional BM25 keyword matching using Reciprocal Rank Fusion (RRF) for ranking.
/// Supports fallback to pure semantic or pure keyword modes.
///
/// # Errors
///
/// * `AppError::InvalidInput` - Query validation failed
/// * `AppError::Other` - Embedding or search execution failed
///
/// # Security
///
/// - **Input Validation**: Sanitizes query
///
/// # Search Modes
///
/// - **"semantic"**: Pure vector similarity
/// - **"keyword"**: Pure BM25 keyword matching
/// - **"hybrid"**: RRF fusion of vector + BM25, exactly as chat searches
/// - **Default**: Hybrid mode if unrecognized
///
/// # Ranking Algorithm
///
/// **Reciprocal Rank Fusion (RRF)**:
/// - Combines rankings from vector and BM25 searches
/// - Score = vector_weight/(k + vector_rank) + keyword_weight/(k + bm25_rank)
/// - k = 10, with 0.7 vector / 0.3 keyword weights
/// - Normalizes final scores to [0, 1]
pub async fn hybrid_search_impl(
    container: &Container,
    query: String,
    limit: usize,
    search_mode: String,
) -> lattice_core::shared::ipc::ApiResult<Vec<SearchResultDto>> {
    use lattice_core::shared::ipc::{ApiResult, ErrorCode};

    // Input validation
    if let Err(e) = container
        .security_context()
        .input_validator()
        .validate_search_query(&query)
    {
        return ApiResult::error(ErrorCode::InvalidInput, e.to_string());
    }

    if let Err(e) = container.get_or_load_embedding().await {
        return ApiResult::error_with_details(
            ErrorCode::ModelNotLoaded,
            "Failed to load embedding model",
            e.to_string(),
        );
    }

    // Determine search mode
    let mode = match search_mode.as_str() {
        "semantic" => LibraryMode::Vector,
        "keyword" => LibraryMode::Keyword,
        "hybrid" => LibraryMode::Hybrid,
        _ => LibraryMode::Hybrid,
    };

    let results = match container
        .hybrid_search_use_case()
        .execute(mode.request(&query, limit))
        .await
    {
        Ok(response) => response.results,
        Err(e) => {
            return ApiResult::error(ErrorCode::ProcessingError, e.to_string());
        }
    };

    // Enrich results
    let enrichment_service = container.search_enrichment_service();
    let search_results = match enrich_hybrid_results(results, enrichment_service).await {
        Ok(results) => results,
        Err(e) => {
            return ApiResult::error(ErrorCode::ProcessingError, e.to_string());
        }
    };

    ApiResult::success(search_results)
}

// Access tracking helper
async fn track_document_access(
    results: &[SearchResultDto],
    document_repo: Arc<dyn DocumentRepository>,
) -> Result<(), AppError> {
    let document_ids: Vec<String> = results
        .iter()
        .filter_map(|r| r.document_id.clone())
        .collect();

    document_repo.record_accesses(&document_ids).await
}

/// Search documents implementation for gateway pattern
///
/// This async function is called directly by the gateway.
/// Async state is stored on heap via Futures.
#[tracing::instrument(skip(container), fields(query = %options.query, limit = ?options.limit))]
pub async fn search_documents_impl(
    container: &Container,
    options: SearchOptions,
) -> Result<EnhancedSearchResponse, AppError> {
    let start_time = std::time::Instant::now();

    container
        .security_context()
        .input_validator()
        .validate_search_query(&options.query)?;

    let limit = options.limit.unwrap_or(10);
    let query_cache = container.query_cache();
    let cache_generation = query_cache.generation();
    let search_mode = match options.search_mode.as_deref() {
        Some("semantic") => LibraryMode::Vector,
        Some("keyword") => LibraryMode::Keyword,
        Some("hybrid") => LibraryMode::Hybrid,
        _ => LibraryMode::Vector,
    };

    let cache_key = QueryCacheKey::new(
        options.query.clone(),
        options.filter.as_ref().map(|f| {
            f.iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect()
        }),
        limit,
        format!("{:?}", search_mode),
        cache_generation,
        container.search.embedding_identity(),
    );

    if let Some(cached) = query_cache.get(&cache_key) {
        container.metrics().record_cache_hit();
        let stats = query_cache.stats();

        let response = EnhancedSearchResponse {
            results: cached.results,
            from_cache: true,
            execution_time_ms: start_time.elapsed().as_millis() as u64,
            cache_stats: Some(CacheStatsDto {
                size: stats.size,
                capacity: stats.capacity,
                hits: stats.hits,
                misses: stats.misses,
                total_time_saved_ms: stats.total_time_saved_ms,
                hit_rate: stats.hit_rate,
            }),
        };

        track_document_access(&response.results, container.document_repository()).await?;

        return Ok(response);
    }

    container.metrics().record_cache_miss();

    let parsed_filter = ParsedSearchFilter::from_options(options.filter.as_ref());
    let mut allowed_docs: Option<HashSet<String>> = None;
    if let Some(ref doc_id) = parsed_filter.document_id {
        intersect_allowlist(&mut allowed_docs, HashSet::from([doc_id.clone()]));
    }
    if !parsed_filter.tags.is_empty() {
        let tag_service = container.library.tag_service();
        for tag in &parsed_filter.tags {
            let tagged_ids = tag_service.search_documents_by_tag(tag).await?;
            intersect_allowlist(&mut allowed_docs, tagged_ids.into_iter().collect());
        }
    }
    if search_mode != LibraryMode::Keyword {
        if let Some(ref space_id) = parsed_filter.space_id {
            let space_ids = crate::features::search::repository::document_ids_in_space(
                container.database(),
                space_id,
            )
            .await?;
            intersect_allowlist(&mut allowed_docs, space_ids);
        }
    }

    let search_results: Vec<SearchResultDto> =
        if allowed_docs.as_ref().is_some_and(HashSet::is_empty) {
            Vec::new()
        } else {
            if search_mode != LibraryMode::Keyword {
                let _ = container.get_or_load_embedding().await?;
            }
            let enrichment_service = container.search_enrichment_service();
            let hybrid_use_case = container.hybrid_search_use_case();
            let needs_post_filter = !parsed_filter.metadata.is_empty();
            let space_id = parsed_filter.space_id.as_deref();
            let allowed_ref = allowed_docs.as_ref();
            let query = &options.query;
            collect_filtered_search_results(
                limit,
                needs_post_filter,
                &parsed_filter.metadata,
                allowed_ref,
                |fetch_limit| {
                    let hybrid_use_case = Arc::clone(&hybrid_use_case);
                    let enrichment_service = Arc::clone(&enrichment_service);
                    async move {
                        let response = hybrid_use_case
                            .execute_scoped(
                                search_mode.request(query, fetch_limit),
                                space_id,
                                allowed_ref,
                            )
                            .await?;
                        let raw_count = response.results.len();
                        let enriched =
                            enrich_hybrid_results(response.results, enrichment_service).await?;
                        Ok((raw_count, enriched))
                    }
                },
            )
            .await?
        };

    let execution_time_ms = start_time.elapsed().as_millis() as u64;
    container.metrics().record_search(execution_time_ms);

    let cached_result = CachedSearchResult {
        results: search_results.clone(),
        cached_at: chrono::Utc::now().timestamp(),
        execution_time_ms,
    };
    query_cache.put_if_generation(cache_key, cached_result);

    let stats = query_cache.stats();
    let response = EnhancedSearchResponse {
        results: search_results,
        from_cache: false,
        execution_time_ms,
        cache_stats: Some(CacheStatsDto {
            size: stats.size,
            capacity: stats.capacity,
            hits: stats.hits,
            misses: stats.misses,
            total_time_saved_ms: stats.total_time_saved_ms,
            hit_rate: stats.hit_rate,
        }),
    };

    track_document_access(&response.results, container.document_repository()).await?;

    Ok(response)
}

/// Find similar implementation for gateway pattern
#[tracing::instrument(skip(container), fields(chunk_id = %chunk_id))]
pub async fn find_similar_impl(
    container: &Container,
    chunk_id: String,
    limit: Option<usize>,
) -> Result<Vec<SearchResultDto>, AppError> {
    let limit = limit.unwrap_or(10);

    let enrichment_service = container.search_enrichment_service();
    let enriched = enrichment_service
        .enrich_results(std::slice::from_ref(&chunk_id))
        .await?;

    let doc_content = enriched
        .get(&chunk_id)
        .ok_or_else(|| AppError::NotFound(format!("Chunk not found: {}", chunk_id)))?;

    let embedding_service = container.get_or_load_embedding().await?;
    let doc_embedding = embedding_service.embed_single(&doc_content.snippet).await?;

    let search_service = container.search_service();
    let results = search_service.search(&doc_embedding, limit + 1)?;

    let filtered: Vec<_> = results
        .into_iter()
        .filter(|r| r.id != chunk_id)
        .take(limit)
        .collect();

    let similar = enrich_vector_results(filtered, enrichment_service).await?;

    Ok(similar)
}
