//! The index as a `VectorSearchPort` and a `SearchServiceTrait`.
use super::search::{DocumentScope, RescoreScratch};
use super::{DirtyState, KeyState, USearchVectorIndex, HNSW_EXPANSION_SEARCH};
use async_trait::async_trait;
use lattice_core::application::contracts::search::engine::SearchResult;
use lattice_core::application::contracts::search::SearchResultRecord;
use lattice_core::application::ports::vector_search_port::VectorIndexEntry;
use lattice_core::application::ports::SearchServiceTrait;
use lattice_core::application::ports::VectorSearchPort;
use lattice_core::shared::error::{AppError, Result};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// How far a compressed vector's approximate rank may misrepresent its true
/// cosine. Quantization perturbs each component slightly, so a candidate can
/// rescore a little above or below its neighbours; the scoped search will not
/// abandon a widening pass over a gap smaller than this.
const RESCORE_ORDER_MARGIN: f32 = 0.05;

/// Shared query parameters for turning candidate keys/distances into scored records.
struct ScopedCollection<'a> {
    query_embedding: &'a [f32],
    threshold: f32,
    target_k: usize,
    top_k: usize,
    rescoring: bool,
}

impl USearchVectorIndex {
    fn search_filtered(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
        scope: Option<DocumentScope<'_>>,
    ) -> Result<Vec<SearchResultRecord>> {
        if query_embedding.len() != self.dimension {
            return Err(AppError::InvalidInput(format!(
                "Query embedding dimension mismatch: expected {}, got {}",
                self.dimension,
                query_embedding.len()
            )));
        }

        if top_k == 0 {
            return Err(AppError::InvalidInput(
                "top_k must be greater than 0".to_string(),
            ));
        }

        if !(0.0..=1.0).contains(&threshold) {
            return Err(AppError::InvalidInput(format!(
                "Threshold must be in [0.0, 1.0], got {}",
                threshold
            )));
        }

        let state = self.state_for_search();
        if self.index.size() == 0 {
            return Ok(Vec::new());
        }
        if matches!(scope, Some(DocumentScope::Allow(allowed)) if allowed.is_empty()) {
            return Ok(Vec::new());
        }

        let index_size = self.index.size();
        let eligible_count = self.eligible_count(&state, scope);
        let target_k = top_k.min(eligible_count);
        if target_k == 0 {
            return Ok(Vec::new());
        }
        let rescoring = self.compression.is_active();
        let mut candidate_k = self.candidate_window(target_k, index_size);
        if scope.is_some() {
            // A predicate keeps out-of-scope neighbours out of the result set
            // but cannot conjure in-scope ones the traversal never reached, so
            // a scoped search still asks for a wider window than an open one.
            let widened_start = target_k.saturating_mul(4).max(32).min(index_size);
            candidate_k = candidate_k.max(widened_start);
        }
        let maximum_candidate_k = if scope.is_some() {
            target_k
                .max(self.max_hnsw_scoped_candidates)
                .min(index_size)
        } else {
            candidate_k
        };
        candidate_k = candidate_k.min(maximum_candidate_k);

        // The stored vectors are truncated/quantized, so the query has to be
        // projected into the same space before USearch can compare them. The
        // untouched `query_embedding` stays the reference for rescoring.
        let projected_query = self.compression.project(query_embedding)?;

        let collection = ScopedCollection {
            query_embedding,
            threshold,
            target_k,
            top_k,
            rescoring,
        };

        // Widen past `HNSW_EXPANSION_SEARCH` (`512 -> 2048 -> 8192 -> 32768`)
        // when out-of-scope clusters starve the default HNSW beam, and fall
        // back to `exact_filtered` if filtered HNSW still underfills `target_k`
        // without proving a score-threshold miss.
        loop {
            let (keys, distances, exact_scope) = self.nearest(
                &state,
                projected_query.as_ref(),
                candidate_k,
                scope,
                query_embedding,
            )?;

            let (results, best_seen, worst_seen) =
                self.collect_scoped_records(&state, &keys, &distances, exact_scope, &collection);

            if results.len() >= target_k || exact_scope || scope.is_none() {
                return Ok(results);
            }

            // When rescoring is active the approximate order USearch returns
            // is not exactly the order of true cosine, so a vector further out
            // can still rescore slightly higher. Give that reordering room, and
            // never trust an underfilled beam (`keys.len() < candidate_k`) or a
            // narrow scoped pass below `HNSW_EXPANSION_SEARCH` to prove that no
            // further in-scope vector meets `threshold`.
            //
            // When the beam IS full (`keys.len() >= candidate_k`) and even its
            // outermost returned neighbor (`worst_seen`) is strictly below
            // `threshold` (with rescore margin), any remaining in-scope vectors
            // further out are below `threshold` too — return the genuine hits
            // collected so far without widening or falling back to `exact_filtered`.
            let trusted_beam = keys.len() >= candidate_k
                && (scope.is_none()
                    || candidate_k >= HNSW_EXPANSION_SEARCH.min(maximum_candidate_k));
            if trusted_beam {
                let margin = if rescoring { RESCORE_ORDER_MARGIN } else { 0.0 };
                let boundary = worst_seen.or(best_seen);
                if let Some(edge) = boundary {
                    if edge + margin < threshold {
                        tracing::debug!(
                            candidate_k,
                            best_similarity = best_seen,
                            worst_similarity = worst_seen,
                            threshold,
                            results_found = results.len(),
                            "USearch search stopping: outer candidate boundary is below threshold"
                        );
                        return Ok(results);
                    }
                }
            }

            if candidate_k >= maximum_candidate_k {
                let Some(active_scope) = scope else {
                    return Ok(results);
                };
                tracing::debug!(
                    candidate_k,
                    eligible_count,
                    target_k,
                    "USearch filtered HNSW underfilled target_k; falling back to exact_filtered"
                );
                let (exact_keys, exact_distances) = self.exact_filtered(
                    &state,
                    projected_query.as_ref(),
                    query_embedding,
                    target_k,
                    active_scope,
                )?;
                let (exact_results, _, _) = self.collect_scoped_records(
                    &state,
                    &exact_keys,
                    &exact_distances,
                    true,
                    &collection,
                );
                return Ok(exact_results);
            }

            let next_k = candidate_k
                .saturating_mul(4)
                .max(HNSW_EXPANSION_SEARCH.saturating_mul(2))
                .max(candidate_k.saturating_add(1))
                .min(maximum_candidate_k);
            tracing::debug!(
                from_candidate_k = candidate_k,
                to_candidate_k = next_k,
                target_k,
                "USearch filtered search widening candidate window past HNSW expansion"
            );
            candidate_k = next_k;
        }
    }

    fn collect_scoped_records(
        &self,
        state: &KeyState,
        keys: &[u64],
        distances: &[f32],
        exact_scope: bool,
        params: &ScopedCollection<'_>,
    ) -> (Vec<SearchResultRecord>, Option<f32>, Option<f32>) {
        let mut results = Vec::new();
        let mut best_seen: Option<f32> = None;
        let mut worst_seen: Option<f32> = None;
        let mut scratch = RescoreScratch::new(if params.rescoring && !exact_scope {
            params.query_embedding.len()
        } else {
            0
        });
        for (&key, &distance) in keys.iter().zip(distances.iter()) {
            let Some(id) = state.key_to_id.get(&key) else {
                continue;
            };
            let (doc_id, chunk_id) = if let Some(m) = state.metadata.get(id) {
                (&*m.document_id, m.chunk_id.as_str())
            } else {
                (id.as_str(), id.as_str())
            };

            // USearch cosine distance = 1.0 - cosine_similarity; rescoring
            // replaces it with the exact full-precision cosine. Threshold
            // is applied to the score we report, not to the lossy one.
            let similarity = if exact_scope {
                1.0 - distance
            } else {
                self.candidate_similarity_into(key, params.query_embedding, distance, &mut scratch)
            };
            if !similarity.is_finite() {
                continue;
            }
            best_seen = Some(best_seen.map_or(similarity, |best: f32| best.max(similarity)));
            worst_seen = Some(worst_seen.map_or(similarity, |worst: f32| worst.min(similarity)));
            if similarity < params.threshold {
                continue;
            }

            results.push(SearchResultRecord {
                doc_id: doc_id.to_string(),
                chunk_id: chunk_id.to_string(),
                score: similarity,
                content: String::new(),
            });
            // Rescoring reorders an approximate USearch window, so the first
            // `top_k` matches USearch handed back are not necessarily the best
            // `top_k`. `exact_scoped` already returns exact-scored matches in
            // descending order.
            if (!params.rescoring || exact_scope) && results.len() >= params.target_k {
                break;
            }
        }

        if params.rescoring && !exact_scope {
            Self::sort_by_score_desc(&mut results, |r| r.score);
        }
        if results.len() > params.top_k {
            results.truncate(params.top_k);
        }
        (results, best_seen, worst_seen)
    }
}

impl VectorSearchPort for USearchVectorIndex {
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
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        self.search_filtered(
            query_embedding,
            top_k,
            threshold,
            allowed_document_ids.map(DocumentScope::Allow),
        )
    }

    fn search_excluded(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
        excluded_document_ids: &HashSet<String>,
    ) -> Result<Vec<SearchResultRecord>> {
        // Always route through `DocumentScope::Deny` even when empty so
        // unattributed keys (missing from `key_to_document`) fail closed
        // consistently.
        self.search_filtered(
            query_embedding,
            top_k,
            threshold,
            Some(DocumentScope::Deny(excluded_document_ids)),
        )
    }

    fn add_embedding(&self, id: String, embedding: Vec<f32>) -> Result<()> {
        self.add_internal(id, embedding, None, None, None)?;
        self.note_mutation()
    }

    fn add_embedding_with_content(
        &self,
        id: String,
        embedding: Vec<f32>,
        content: String,
        chunk_id: String,
        document_id: String,
    ) -> Result<()> {
        self.add_internal(
            id,
            embedding,
            Some(content),
            Some(chunk_id),
            Some(document_id),
        )?;
        self.note_mutation()
    }

    fn publish_embeddings(&self, entries: Vec<VectorIndexEntry>) -> Result<()> {
        // Validate before changing the runtime index. IDs come from committed
        // SQLite rows; an existing ID is the same immutable chunk on a retry.
        if entries
            .iter()
            .any(|entry| entry.embedding.len() != self.dimension)
        {
            return Err(AppError::InvalidInput(
                "Embedding dimension mismatch during publication".into(),
            ));
        }
        let mut changed = false;
        let mut first_err: Option<AppError> = None;
        for entry in entries {
            match self.insert_internal(
                entry.id,
                entry.embedding,
                Some(entry.content),
                Some(entry.chunk_id),
                Some(entry.document_id),
                true,
            ) {
                Ok(inserted) => changed |= inserted,
                Err(e) => {
                    first_err = Some(e);
                    break;
                }
            }
        }
        if changed {
            let persist_result = self.note_mutation();
            if let Some(err) = first_err {
                if let Err(persist_err) = persist_result {
                    tracing::warn!(
                        error = %persist_err,
                        "Failed to record partial publication after batch error"
                    );
                }
                return Err(err);
            }
            persist_result?;
        } else if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    fn remove_embedding(&self, id: &str) -> Result<()> {
        self.remove_embeddings(&[id.to_owned()])
    }

    fn remove_embeddings(&self, ids: &[String]) -> Result<()> {
        let mut state = self.state.write();
        let mut changed = false;
        let mut first_err: Option<AppError> = None;
        for id in ids {
            let Some(&key) = state.id_to_key.get(id) else {
                continue;
            };
            if let Err(e) = self.index.remove(key) {
                first_err = Some(AppError::InternalError(format!(
                    "Failed to remove embedding from USearch: {}",
                    e
                )));
                break;
            }
            state.id_to_key.remove(id);
            state.key_to_id.remove(&key);
            state.key_to_document.remove(&key);
            let document_id: Arc<str> = state
                .metadata
                .remove(id)
                .map_or_else(|| Arc::from(id.as_str()), |meta| meta.document_id);
            if let Some(keys) = state.document_to_keys.get_mut(&*document_id) {
                keys.remove(&key);
                if keys.is_empty() {
                    state.document_to_keys.remove(&*document_id);
                }
            }
            changed = true;
            if let Some(store) = self.rescore.as_ref() {
                if let Err(e) = store.remove(key) {
                    first_err = Some(e);
                    break;
                }
            }
        }
        drop(state);
        if changed {
            let persist_result = self.note_mutation();
            if let Some(err) = first_err {
                if let Err(persist_err) = persist_result {
                    tracing::warn!(
                        error = %persist_err,
                        "Failed to record partial removal after batch error"
                    );
                }
                return Err(err);
            }
            persist_result?;
        } else if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        let mut state = self.state.write();
        self.index.reset().map_err(|e| {
            AppError::InternalError(format!("Failed to reset USearch index: {}", e))
        })?;
        // Keys restart at 1 after a reset, so stale slots would otherwise be
        // reused with another chunk's vector still in them.
        if let Some(store) = self.rescore.as_ref() {
            store.clear()?;
        }
        state.id_to_key.clear();
        state.key_to_id.clear();
        state.key_to_document.clear();
        state.metadata.clear();
        state.document_to_keys.clear();
        self.next_key.store(1, Ordering::SeqCst);
        drop(state);
        // No save here: during a rebuild (`rebuilding == true`), keep `dirty`
        // unset so dropping an incomplete/cancelled rebuild never flushes an
        // empty or partial graph over a valid on-disk snapshot.
        if self.rebuilding.load(Ordering::Acquire) {
            *self.dirty.lock() = DirtyState::default();
        } else if !self.discarded.load(Ordering::Acquire) {
            self.dirty.lock().mark();
        }
        Ok(())
    }

    fn count(&self) -> usize {
        self.state.read().id_to_key.len()
    }

    fn dimension(&self) -> usize {
        self.dimension
    }
}

#[async_trait]
impl SearchServiceTrait for USearchVectorIndex {
    fn search(&self, query_embedding: &[f32], top_k: usize) -> Result<Vec<SearchResult>> {
        let state = self.state_for_search();
        if self.index.size() == 0 {
            return Ok(Vec::new());
        }

        let start = std::time::Instant::now();

        // Over-fetch when the stored vectors are lossy; the exact top-k is a
        // subset of the wider window, not a prefix of it.
        let candidate_k = self.candidate_window(top_k, self.index.size());
        let projected_query = self.compression.project(query_embedding)?;

        let (keys, distances, _) = self.nearest(
            &state,
            projected_query.as_ref(),
            candidate_k,
            None,
            query_embedding,
        )?;

        let mut scratch = RescoreScratch::new(if self.rescore.is_some() {
            query_embedding.len()
        } else {
            0
        });
        let mut results: Vec<SearchResult> = keys
            .iter()
            .zip(distances.iter())
            .enumerate()
            .filter_map(|(idx, (&key, &distance))| {
                let similarity =
                    self.candidate_similarity_into(key, query_embedding, distance, &mut scratch);
                if !similarity.is_finite() {
                    return None;
                }
                state.key_to_id.get(&key).map(|id| {
                    let (resolved_chunk_id, resolved_document_id) =
                        if let Some(metadata) = state.metadata.get(id) {
                            (
                                metadata.chunk_id.clone(),
                                Some(metadata.document_id.to_string()),
                            )
                        } else if let Some(stripped_chunk_id) = id.strip_prefix("emb_") {
                            // Backward compatibility: legacy indexes may only store embedding IDs.
                            // The DB convention is emb_<chunk_id>, so recover the chunk ID here.
                            (stripped_chunk_id.to_string(), None)
                        } else {
                            (id.clone(), None)
                        };

                    SearchResult {
                        id: resolved_chunk_id,
                        score: similarity,
                        index: idx,
                        filename: None,
                        mime_type: None,
                        size_bytes: None,
                        created_at: None,
                        content: None,
                        file_id: resolved_document_id.clone(),
                        file_path: None,
                        file_name: None,
                        file_extension: None,
                        file_category: None,
                        is_indexed: None,
                        document_id: resolved_document_id,
                        snippet: None,
                        chunk_index: None,
                        updated_at: None,
                    }
                })
            })
            .collect();

        if self.compression.is_active() {
            Self::sort_by_score_desc(&mut results, |r| r.score);
            results.truncate(top_k);
            // `index` is the caller-visible rank, so it has to follow the
            // rescored order rather than USearch's approximate one.
            for (rank, result) in results.iter_mut().enumerate() {
                result.index = rank;
            }
        }

        let duration = start.elapsed();
        tracing::debug!(
            duration_ms = duration.as_millis(),
            results_found = results.len(),
            index_size = self.index.size(),
            "USearch vector search completed"
        );

        Ok(results)
    }

    async fn search_with_metadata(
        &self,
        query_embedding: &[f32],
        top_k: usize,
    ) -> Result<Vec<SearchResult>> {
        // Metadata enrichment happens at higher layers (SearchEnrichmentService).
        // `self` is borrowed (not `Arc<Self>`), so `spawn_blocking` cannot capture
        // it directly; use `block_in_place` on multi-threaded Tokio runtimes so
        // the worker hands off its queued tasks while the HNSW search runs.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| {
                    SearchServiceTrait::search(self, query_embedding, top_k)
                })
            }
            _ => SearchServiceTrait::search(self, query_embedding, top_k),
        }
    }

    fn search_with_threshold(
        &self,
        query_embedding: &[f32],
        top_k: usize,
        threshold: f32,
    ) -> Result<Vec<SearchResult>> {
        let results = SearchServiceTrait::search(self, query_embedding, top_k)?;
        Ok(results
            .into_iter()
            .filter(|r| r.score.is_finite() && r.score >= threshold)
            .collect())
    }

    fn batch_search(
        &self,
        query_embeddings: &[Vec<f32>],
        top_k: usize,
    ) -> Result<Vec<Vec<SearchResult>>> {
        query_embeddings
            .iter()
            .map(|query| SearchServiceTrait::search(self, query, top_k))
            .collect()
    }
}
