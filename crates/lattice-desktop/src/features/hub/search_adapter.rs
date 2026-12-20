//! Hub `PassageSearch` adapter over `HybridSearchFactory`.
//!
//! Enforces `EffectiveScope` **before ranking** in both branches:
//! - Lexical (FTS5): SQL `EXISTS`/`NOT EXISTS` predicates in [`HubScopedTextSearch`]
//!   binding only the handful of granted vault IDs.
//! - Vector (USearch): cached `Arc<HashSet<String>>` deny-set (when
//!   `read_vaults == All`) or allow-set (when `read_vaults == Only(...)`),
//!   invalidated via `hub_scope_state.generation`, executed inside USearch via
//!   `VectorSearchPort::search_excluded` / `search_scoped`.
//!
//! Calls `HybridSearchTrait::search_branches` → `fuse` directly so single-branch
//! vector failure surfaces as `Degradation::EmbeddingsUnavailable` while lexical
//! results are still returned.

use crate::features::hub::repository::scope_sql;
use crate::features::hub::repository::search_repo::{self, HubScopedTextSearch, RankedChunk};
use async_trait::async_trait;
use lattice_core::application::contracts::search::{BranchKind, SearchResultRecord};
use lattice_core::application::ports::hybrid_search::HybridSearchFactory;
use lattice_core::application::ports::vector_search_port::VectorIndexEntry;
use lattice_core::application::ports::{EmbeddingPort, TextSearchPort, VectorSearchPort};
use lattice_core::shared::constants::{
    DEFAULT_KEYWORD_FUSION_WEIGHT, DEFAULT_VECTOR_FUSION_WEIGHT,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    Degradation, GrantableSensitivity, HubError, HubResult, InstanceId, Passage, PassageQuery,
    SearchPage, Sensitivity, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use lattice_hub::ports::PassageSearch;
use lru::LruCache;
use parking_lot::Mutex;
use std::collections::{BTreeSet, HashSet};
use std::num::NonZeroUsize;
use std::sync::Arc;

// Bounds cached scope ID sets across concurrent clients while preventing
// unbounded cache growth if many distinct vault combinations are queried.
const SCOPE_CACHE_CAPACITY: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ScopeCacheKey {
    Deny {
        generation: i64,
        default_sensitivity: Sensitivity,
        ceiling: GrantableSensitivity,
    },
    Allow {
        generation: i64,
        default_sensitivity: Sensitivity,
        ceiling: GrantableSensitivity,
        vaults: BTreeSet<VaultId>,
    },
}

#[derive(Clone)]
enum VectorFilter {
    Deny(Arc<HashSet<String>>),
    Allow(Arc<HashSet<String>>),
}

struct ScopeVectorCache {
    entries: Mutex<LruCache<ScopeCacheKey, Arc<HashSet<String>>>>,
}

impl ScopeVectorCache {
    fn new() -> Self {
        let cap = NonZeroUsize::new(SCOPE_CACHE_CAPACITY).unwrap_or(NonZeroUsize::MIN);
        Self {
            entries: Mutex::new(LruCache::new(cap)),
        }
    }

    fn get(&self, key: &ScopeCacheKey) -> Option<Arc<HashSet<String>>> {
        self.entries.lock().get(key).cloned()
    }

    fn put(&self, key: ScopeCacheKey, set: Arc<HashSet<String>>) {
        self.entries.lock().put(key, set);
    }
}

/// Adapts Lattice's `HybridSearchFactory`, vector index, and SQLite FTS5
/// tables to `lattice_hub::ports::PassageSearch`.
pub struct HubPassageSearch {
    database: Database,
    vector_search: Arc<dyn VectorSearchPort>,
    embedder: Arc<dyn EmbeddingPort>,
    hybrid_factory: Arc<dyn HybridSearchFactory>,
    default_sensitivity: Sensitivity,
    instance_id: InstanceId,
    scope_cache: ScopeVectorCache,
}

impl HubPassageSearch {
    pub fn new(
        database: Database,
        vector_search: Arc<dyn VectorSearchPort>,
        embedder: Arc<dyn EmbeddingPort>,
        hybrid_factory: Arc<dyn HybridSearchFactory>,
        default_sensitivity: Sensitivity,
        instance_id: InstanceId,
    ) -> Self {
        Self {
            database,
            vector_search,
            embedder,
            hybrid_factory,
            default_sensitivity,
            instance_id,
            scope_cache: ScopeVectorCache::new(),
        }
    }

    async fn resolve_vector_filter(
        &self,
        scope: &EffectiveScope,
    ) -> HubResult<Option<VectorFilter>> {
        let Some(ceiling) = scope.read_ceiling() else {
            return Ok(None);
        };
        let generation = scope_sql::current_scope_generation(&self.database).await?;
        match scope.vaults() {
            VaultSelector::All => {
                let key = ScopeCacheKey::Deny {
                    generation,
                    default_sensitivity: self.default_sensitivity,
                    ceiling,
                };
                if let Some(cached) = self.scope_cache.get(&key) {
                    return Ok(Some(VectorFilter::Deny(cached)));
                }
                let (loaded_gen, denied_ids) = scope_sql::load_denied_document_ids_with_generation(
                    &self.database,
                    ceiling,
                    self.default_sensitivity,
                )
                .await?;
                let denied = Arc::new(denied_ids);
                let cache_key = ScopeCacheKey::Deny {
                    generation: loaded_gen,
                    default_sensitivity: self.default_sensitivity,
                    ceiling,
                };
                self.scope_cache.put(cache_key, Arc::clone(&denied));
                Ok(Some(VectorFilter::Deny(denied)))
            }
            VaultSelector::Only(vaults) => {
                if vaults.is_empty() {
                    return Ok(Some(VectorFilter::Allow(Arc::new(HashSet::new()))));
                }
                let key = ScopeCacheKey::Allow {
                    generation,
                    default_sensitivity: self.default_sensitivity,
                    ceiling,
                    vaults: vaults.clone(),
                };
                if let Some(cached) = self.scope_cache.get(&key) {
                    return Ok(Some(VectorFilter::Allow(cached)));
                }
                let (loaded_gen, allowed_ids) =
                    scope_sql::load_allowed_document_ids_with_generation(
                        &self.database,
                        scope,
                        self.default_sensitivity,
                    )
                    .await?;
                let allowed = Arc::new(allowed_ids);
                let cache_key = ScopeCacheKey::Allow {
                    generation: loaded_gen,
                    default_sensitivity: self.default_sensitivity,
                    ceiling,
                    vaults: vaults.clone(),
                };
                self.scope_cache.put(cache_key, Arc::clone(&allowed));
                Ok(Some(VectorFilter::Allow(allowed)))
            }
        }
    }
}

#[async_trait]
impl PassageSearch for HubPassageSearch {
    async fn search(
        &self,
        q: &PassageQuery,
        scope: &EffectiveScope,
    ) -> HubResult<SearchPage<Passage>> {
        let Some(filter) = self.resolve_vector_filter(scope).await? else {
            return Ok(SearchPage::ok(Vec::new()));
        };

        let scoped_vectors = Arc::new(HubScopedVectorSearch {
            inner: Arc::clone(&self.vector_search),
            filter,
        }) as Arc<dyn VectorSearchPort>;
        let scoped_text = Arc::new(HubScopedTextSearch::new(
            self.database.clone(),
            scope.clone(),
            self.default_sensitivity,
        )) as Arc<dyn TextSearchPort>;

        let hybrid =
            self.hybrid_factory
                .hybrid(Arc::clone(&self.embedder), scoped_vectors, scoped_text);

        let branches = hybrid
            .search_branches(
                &q.query,
                None,
                None,
                q.limit,
                DEFAULT_VECTOR_FUSION_WEIGHT,
                DEFAULT_KEYWORD_FUSION_WEIGHT,
            )
            .await;

        let vector_answered = branches
            .branches
            .iter()
            .any(|branch| branch.kind == BranchKind::Vector);
        let lexical_answered = branches
            .branches
            .iter()
            .any(|branch| branch.kind == BranchKind::Lexical);

        if branches.answered == 0 {
            return Err(HubError::Internal(
                "document search failed in both vector and lexical branches".into(),
            ));
        }

        let fused = hybrid.fuse(branches.branches, q.limit);
        let ranked: Vec<RankedChunk> = fused
            .into_iter()
            .map(|result| RankedChunk {
                chunk_id: result.id,
                score: result.score,
            })
            .collect();

        let passages = search_repo::hydrate_passages(
            &self.database,
            &ranked,
            scope,
            self.default_sensitivity,
            &self.instance_id,
        )
        .await?;

        if lexical_answered && !vector_answered {
            Ok(SearchPage::degraded(
                passages,
                Degradation::EmbeddingsUnavailable,
            ))
        } else {
            Ok(SearchPage::ok(passages))
        }
    }
}

/// Intercepts `HybridSearchUseCase`'s vector branch to enforce an `Arc<HashSet>`
/// allow-set or compact deny-set inside USearch before ranking.
struct HubScopedVectorSearch {
    inner: Arc<dyn VectorSearchPort>,
    filter: VectorFilter,
}

impl VectorSearchPort for HubScopedVectorSearch {
    fn search(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
    ) -> Result<Vec<SearchResultRecord>> {
        self.search_scoped(query_embedding, top_k, threshold, None)
    }

    fn search_scoped(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
        _allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        match &self.filter {
            VectorFilter::Deny(denied) => {
                self.inner
                    .search_excluded(query_embedding, top_k, threshold, denied.as_ref())
            }
            VectorFilter::Allow(allowed) => {
                if allowed.is_empty() {
                    return Ok(Vec::new());
                }
                self.inner
                    .search_scoped(query_embedding, top_k, threshold, Some(allowed.as_ref()))
            }
        }
    }

    fn search_excluded(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
        _excluded_document_ids: &HashSet<String>,
    ) -> Result<Vec<SearchResultRecord>> {
        self.search_scoped(query_embedding, top_k, threshold, None)
    }

    fn add_embedding(&self, _id: String, _embedding: Vec<f32>) -> Result<()> {
        Err(AppError::InternalError(
            "HubScopedVectorSearch is read-only".into(),
        ))
    }

    fn publish_embeddings(&self, _entries: Vec<VectorIndexEntry>) -> Result<()> {
        Err(AppError::InternalError(
            "HubScopedVectorSearch is read-only".into(),
        ))
    }

    fn remove_embedding(&self, _id: &str) -> Result<()> {
        Err(AppError::InternalError(
            "HubScopedVectorSearch is read-only".into(),
        ))
    }

    fn clear(&self) -> Result<()> {
        Err(AppError::InternalError(
            "HubScopedVectorSearch is read-only".into(),
        ))
    }

    fn count(&self) -> usize {
        self.inner.count()
    }

    fn dimension(&self) -> usize {
        self.inner.dimension()
    }
}
