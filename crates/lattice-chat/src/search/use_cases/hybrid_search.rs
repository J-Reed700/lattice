//! # Hybrid Search Use Case
//!
//! The library search. Chat's first pass and its follow-up `semantic_search`
//! calls, the tool executor, the search page and the retrieval evaluation's
//! production mode all run this one orchestrator, so a number the evaluation
//! reports describes what chat does.
//!
//! ## Algorithm
//!
//! 1. Embed the query, then run the dense vector branch and the BM25 branch
//!    at once. A failed branch costs the query that branch, never the other's
//!    results.
//! 2. Fuse the ranked lists by weighted reciprocal rank
//!    ([`ReciprocalRankFusion`]), capping how many passages one document may
//!    place before every other document has had a turn.
//! 3. Optionally re-order the head of the fused list with the cross-encoder
//!    ([`HybridSearchUseCase::rerank`]).
//!
//! A caller searching several rewrites of one question collects each query's
//! `QueryBranches` and fuses them all in one [`HybridSearchUseCase::fuse`],
//! the same fusion a single query gets.

mod rerank;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::search::engine::reranker::Reranker;
use crate::search::mapper::SearchMapper;
use lattice_core::application::contracts::search::{
    fuse_scored, BranchKind, FusionStrategy, QueryBranches, RankedBranch, ScoredBranch,
    ScoredEntry, SearchModeDto, SearchRequestDto, SearchResponseDto, SearchResultDto,
    SearchResultRecord,
};
use lattice_core::application::ports::{
    ChunkRepositoryPort, EmbeddingPort, TextSearchPort, VectorSearchPort,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::text::{identity_form, safe_truncate};
use tracing::{debug, info, warn};

/// Candidates each branch is asked for, per fused result wanted. Fusion can
/// only promote what some branch returned.
const BRANCH_DEPTH: usize = 3;

/// The vector branch's cosine floor in a hybrid search. Low on purpose:
/// fusion orders by rank and never thresholds, so the floor only keeps out
/// neighbours too remote to deserve a rank.
const HYBRID_VECTOR_FLOOR: f32 = 0.15;

/// Hybrid search use case: the one library search orchestrator.
///
/// ## Dependencies
///
/// - `EmbeddingPort`: embeds the query
/// - `VectorSearchPort`: the dense branch
/// - `TextSearchPort`: the BM25 branch
/// - optionally a `ChunkRepositoryPort` that supplies chunk bodies and
///   attachment ids, and a `Reranker`
pub struct HybridSearchUseCase {
    embedding_service: Arc<dyn EmbeddingPort>,
    vector_search: Arc<dyn VectorSearchPort>,
    text_search: Arc<dyn TextSearchPort>,
    chunk_repository: Option<Arc<dyn ChunkRepositoryPort>>,
    reranker: Option<Arc<dyn Reranker>>,
    rrf_k: f32,
    fusion_strategy: FusionStrategy,
}

impl HybridSearchUseCase {
    /// Create a new hybrid search use case.
    pub fn new(
        embedding_service: Arc<dyn EmbeddingPort>,
        vector_search: Arc<dyn VectorSearchPort>,
        text_search: Arc<dyn TextSearchPort>,
    ) -> Self {
        Self {
            embedding_service,
            vector_search,
            text_search,
            chunk_repository: None,
            reranker: None,
            rrf_k: lattice_core::shared::constants::DEFAULT_RRF_K,
            fusion_strategy: FusionStrategy::default(),
        }
    }

    /// Read chunk bodies from the repository rather than the index, and leave
    /// chat attachments out of vault-wide vector searches.
    #[must_use]
    pub fn with_chunk_repository(mut self, repository: Arc<dyn ChunkRepositoryPort>) -> Self {
        self.chunk_repository = Some(repository);
        self
    }

    /// Attach the cross-encoder [`Self::rerank`] uses.
    #[must_use]
    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.reranker = Some(reranker);
        self
    }

    /// Override the reciprocal-rank-fusion constant. The application keeps
    /// [`DEFAULT_RRF_K`](lattice_core::shared::constants::DEFAULT_RRF_K); the
    /// evaluation sweeps it.
    #[must_use]
    pub fn with_rrf_k(mut self, rrf_k: f32) -> Self {
        self.rrf_k = rrf_k;
        self.fusion_strategy = self.fusion_strategy.with_rrf_k(rrf_k);
        self
    }

    /// Select the branch fusion strategy.
    #[must_use]
    pub fn with_fusion_strategy(mut self, strategy: FusionStrategy) -> Self {
        self.fusion_strategy = strategy;
        if let FusionStrategy::ReciprocalRank { k } | FusionStrategy::AdaptiveReciprocalRank { k } =
            strategy
        {
            self.rrf_k = k;
        }
        self
    }

    /// The embedding model the vector branch queries with.
    pub fn model_identity(&self) -> String {
        self.embedding_service.model_identity()
    }

    /// Run the vector branch without blocking the executor.
    ///
    /// The USearch query is synchronous, CPU-bound and can take tens of
    /// milliseconds over a large index. Awaiting it inline inside a `join!`
    /// stalls the whole runtime thread — including the lexical branch that was
    /// supposed to be running beside it.
    ///
    /// A search with no allow-list is a vault-wide one, and a file attached to
    /// a chat is not part of the vault. We query attached document IDs (using
    /// `idx_documents_owner_conversation`) and push the exclusion directly into
    /// `VectorSearchPort::search_excluded` (`DocumentScope::Deny`) so HNSW
    /// traversal and disk rescoring stay proportional to `top_k` instead of
    /// inflating `top_k` by every attachment chunk in history. A scoped search
    /// keeps attachments, because chat's allow-list names its own attachments
    /// on purpose.
    async fn vector_branch(
        &self,
        query_embedding: Vec<f32>,
        top_k: usize,
        threshold: f32,
        allowed_document_ids: Option<HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        let excluded_doc_ids: Option<HashSet<String>> =
            match (&allowed_document_ids, &self.chunk_repository) {
                (None, Some(repository)) => {
                    let docs: HashSet<String> = repository
                        .find_conversation_attached_document_ids()
                        .await?
                        .into_iter()
                        .collect();
                    (!docs.is_empty()).then_some(docs)
                }
                _ => None,
            };
        let vector_search = Arc::clone(&self.vector_search);
        let mut results = tokio::task::spawn_blocking(move || {
            if let Some(excluded) = excluded_doc_ids.as_ref() {
                vector_search.search_excluded(&query_embedding, top_k, threshold, excluded)
            } else {
                vector_search.search_scoped(
                    &query_embedding,
                    top_k,
                    threshold,
                    allowed_document_ids.as_ref(),
                )
            }
        })
        .await
        .map_err(|error| {
            AppError::InternalError(format!("Vector search task failed: {error}"))
        })??;
        if let Some(repository) = &self.chunk_repository {
            let ids = results
                .iter()
                .map(|result| result.chunk_id.clone())
                .collect::<Vec<_>>();
            let content = repository.find_content_by_ids(&ids).await?;
            for result in &mut results {
                if let Some(text) = content.get(&result.chunk_id) {
                    result.content.clone_from(text);
                }
            }
        }
        Ok(results)
    }

    /// Execute a vault-wide search.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - A single-branch search's branch fails
    /// - Every branch of a hybrid search fails
    pub async fn execute(&self, request: SearchRequestDto) -> Result<SearchResponseDto> {
        self.execute_scoped(request, None, None).await
    }

    /// Run the app's default hybrid search — the same fused request chat and
    /// the search page send — hard-scoped to `allowed_document_ids`.
    ///
    /// A convenience for callers that want the default mode without naming
    /// the request DTO: the mode and fusion weights are the app's defaults,
    /// so only the query and the scope vary.
    pub async fn execute_hybrid_scoped(
        &self,
        query: &str,
        limit: usize,
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<SearchResponseDto> {
        self.execute_scoped(
            SearchRequestDto::hybrid(query, limit),
            None,
            allowed_document_ids,
        )
        .await
    }

    /// Execute a search under an optional hard scope: a space's memberships
    /// and/or an explicit document allow-list, both applied before the limit.
    ///
    /// `Vector` and `BM25` run that one branch. `Hybrid` runs every branch
    /// ([`Self::search_branches`]) and fuses them ([`Self::fuse`]); it ignores
    /// `threshold`, because its vector floor is part of the fusion's tuning.
    pub async fn execute_scoped(
        &self,
        request: SearchRequestDto,
        space_id: Option<&str>,
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<SearchResponseDto> {
        let start = std::time::Instant::now();
        let limit = request.limit.unwrap_or(10);
        info!(
            query_len = request.query.len(),
            limit = limit,
            mode = ?request.mode,
            threshold = request.threshold,
            space_scoped = space_id.is_some() || allowed_document_ids.is_some(),
            "HybridSearchUseCase execute"
        );

        // Every arm reports its time when it returns, not here before any
        // branch has run.
        let elapsed_ms = || start.elapsed().as_millis() as u64;
        match request.mode {
            SearchModeDto::Vector => {
                let threshold = request.threshold.unwrap_or(0.5);
                let query_embedding = self.embedding_service.embed_query(&request.query).await?;
                let vector_port_dtos = self
                    .vector_branch(
                        query_embedding,
                        limit,
                        threshold,
                        allowed_document_ids.cloned(),
                    )
                    .await?;
                let vector_results = SearchMapper::port_dtos_to_domain(vector_port_dtos);
                Ok(SearchMapper::to_response_dto(vector_results, elapsed_ms()))
            }
            SearchModeDto::BM25 => {
                let text_port_dtos = self
                    .text_search
                    .search_scoped(&request.query, limit, space_id, allowed_document_ids)
                    .await?;
                let text_results = SearchMapper::port_dtos_to_domain(text_port_dtos);
                Ok(SearchMapper::to_response_dto(text_results, elapsed_ms()))
            }
            SearchModeDto::Hybrid {
                vector_weight,
                bm25_weight,
            } => {
                let query = self
                    .search_branches(
                        &request.query,
                        space_id,
                        allowed_document_ids,
                        limit,
                        vector_weight,
                        bm25_weight,
                    )
                    .await;
                if query.answered == 0 {
                    return Err(AppError::ServiceNotAvailable(
                        "Document search failed in both vector and keyword retrieval".into(),
                    ));
                }
                let results = self.fuse(query.branches, limit);
                debug!(
                    fused_count = results.len(),
                    preview = summarize(&results, 8),
                    "Hybrid fused results"
                );
                Ok(SearchResponseDto {
                    total: results.len(),
                    results,
                    query_time_ms: elapsed_ms(),
                })
            }
        }
    }

    /// One query through every branch, each ranking returned with its fusion
    /// weight and none of them fused yet. Each branch is asked for
    /// `BRANCH_DEPTH` times `limit` candidates.
    ///
    /// The two weights are scaled to sum to one, and two non-positive weights
    /// fuse evenly.
    pub async fn search_branches(
        &self,
        query: &str,
        space_id: Option<&str>,
        allowed_document_ids: Option<&HashSet<String>>,
        limit: usize,
        vector_weight: f32,
        bm25_weight: f32,
    ) -> QueryBranches {
        let depth = limit.saturating_mul(BRANCH_DEPTH);
        let (vector_weight, lexical_weight) = normalized_weights(vector_weight, bm25_weight);
        let (vector, lexical) = tokio::join!(
            async {
                let embedding = self.embedding_service.embed_query(query).await?;
                self.vector_branch(
                    embedding,
                    depth,
                    HYBRID_VECTOR_FLOOR,
                    allowed_document_ids.cloned(),
                )
                .await
            },
            self.text_search
                .search_scoped(query, depth, space_id, allowed_document_ids)
        );

        let mut query_branches = QueryBranches::default();
        for (kind, weight, score_floor, outcome) in [
            (
                BranchKind::Vector,
                vector_weight,
                HYBRID_VECTOR_FLOOR,
                vector,
            ),
            (BranchKind::Lexical, lexical_weight, 0.0, lexical),
        ] {
            match outcome {
                Ok(port_dtos) => {
                    info!(
                        branch = ?kind,
                        result_count = port_dtos.len(),
                        "Search branch completed"
                    );
                    query_branches.answered += 1;
                    query_branches.branches.push(RankedBranch {
                        kind,
                        weight,
                        score_floor,
                        results: result_dtos(port_dtos),
                    });
                }
                Err(error) => warn!(branch = ?kind, %error, "A search branch failed"),
            }
        }
        query_branches
    }

    /// Fuse ranked lists into one of at most `limit` results using the
    /// configured [`FusionStrategy`].
    ///
    /// The first list to return a passage supplies it, with the fused score. A
    /// passage whose text is the same text as one already placed
    /// ([`identity_form`]: the same file indexed twice, a template block
    /// repeated on chunk boundaries) is dropped, so the better-ranked copy is
    /// the one cited; a passage that differs by a single character is kept,
    /// since which of two near copies answers is the query's question, not
    /// fusion's. Each result reports its best rank, and the score at that rank,
    /// in the vector and BM25 lists it appeared in.
    pub fn fuse(&self, branches: Vec<RankedBranch>, limit: usize) -> Vec<SearchResultDto> {
        self.fuse_with_strategy(branches, limit, self.fusion_strategy)
    }

    /// Fuse ranked lists strictly by weighted reciprocal rank, ignoring entry
    /// score magnitudes. Used for merging already-fused passes whose scores
    /// sit on incompatible scales (e.g. cross-encoder probabilities and RRF
    /// weights).
    pub fn fuse_ranked(&self, branches: Vec<RankedBranch>, limit: usize) -> Vec<SearchResultDto> {
        self.fuse_with_strategy(
            branches,
            limit,
            FusionStrategy::ReciprocalRank { k: self.rrf_k },
        )
    }

    fn fuse_with_strategy(
        &self,
        branches: Vec<RankedBranch>,
        limit: usize,
        strategy: FusionStrategy,
    ) -> Vec<SearchResultDto> {
        let mut payloads: HashMap<String, SearchResultDto> = HashMap::new();
        let mut signals: HashMap<String, BranchSignals> = HashMap::new();
        let mut scored_branches = Vec::with_capacity(branches.len());
        for branch in branches {
            let mut entries = Vec::with_capacity(branch.results.len());
            let mut seen = HashSet::new();
            for (rank, result) in branch.results.into_iter().enumerate() {
                entries.push(ScoredEntry::new(result.id.clone(), result.score));
                if !seen.insert(result.id.clone()) {
                    continue;
                }
                signals.entry(result.id.clone()).or_default().record(
                    branch.kind,
                    rank,
                    result.score,
                );
                payloads.entry(result.id.clone()).or_insert(result);
            }
            scored_branches.push(ScoredBranch::new(
                branch.weight,
                branch.score_floor,
                entries,
            ));
        }

        let mut placed_texts = HashSet::new();
        let mut fused = Vec::new();
        for entry in fuse_scored(strategy, scored_branches) {
            if fused.len() >= limit {
                break;
            }
            let Some(mut result) = payloads.remove(&entry.id) else {
                continue;
            };
            // A dense hit from an index without a chunk store arrives with
            // no text; an empty text identifies nothing.
            let text = identity_form(&result.content);
            if !text.is_empty() && !placed_texts.insert(text) {
                continue;
            }
            result.score = entry.score;
            if let Some(signal) = signals.get(&entry.id) {
                signal.apply(&mut result);
            }
            fused.push(result);
        }
        fused
    }
}

/// A result's best rank, and the score at that rank, in the vector and BM25
/// lists of one fusion.
#[derive(Debug, Default)]
struct BranchSignals {
    vector: Option<(usize, f32)>,
    bm25: Option<(usize, f32)>,
}

impl BranchSignals {
    fn record(&mut self, kind: BranchKind, rank: usize, score: f32) {
        let slot = match kind {
            BranchKind::Vector => &mut self.vector,
            BranchKind::Lexical => &mut self.bm25,
            BranchKind::Fused => return,
        };
        if slot.is_none_or(|(best, _)| rank < best) {
            *slot = Some((rank, score));
        }
    }

    fn apply(&self, result: &mut SearchResultDto) {
        if let Some((rank, score)) = self.vector {
            result.vector_rank = Some(rank);
            result.vector_score = Some(score);
        }
        if let Some((rank, score)) = self.bm25 {
            result.bm25_rank = Some(rank);
            result.bm25_score = Some(score);
        }
    }
}

/// Branch weights scaled to sum to one. Two non-positive weights mean "no
/// preference", not "no fusion", and fuse evenly.
fn normalized_weights(vector_weight: f32, bm25_weight: f32) -> (f32, f32) {
    let (vector, lexical) = (vector_weight.max(0.0), bm25_weight.max(0.0));
    let total = vector + lexical;
    if total <= f32::EPSILON {
        (0.5, 0.5)
    } else {
        (vector / total, lexical / total)
    }
}

fn result_dtos(port_dtos: Vec<SearchResultRecord>) -> Vec<SearchResultDto> {
    SearchMapper::port_dtos_to_domain(port_dtos)
        .into_iter()
        .map(SearchMapper::to_dto)
        .collect()
}

fn summarize(results: &[SearchResultDto], max_items: usize) -> String {
    if results.is_empty() {
        return "<none>".to_string();
    }
    results
        .iter()
        .take(max_items)
        .map(|result| {
            format!(
                "{}|score={:.4}|doc={}|snippet=\"{}\"",
                result.id,
                result.score,
                result.document_id.as_deref().unwrap_or("-"),
                safe_truncate(&result.content, 48)
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}
