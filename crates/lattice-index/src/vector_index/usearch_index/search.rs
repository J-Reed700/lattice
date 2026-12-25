//! Nearest-neighbour lookup: the HNSW graph walk, exact scoped scans and candidate rescoring.
use super::{KeyState, USearchVectorIndex};
use crate::vector_index::vector_ops::cosine_similarity_simd;
use lattice_core::shared::error::{AppError, Result};
use std::cmp::Ordering as CmpOrdering;
use std::collections::{BinaryHeap, HashSet};
#[cfg(test)]
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy)]
struct ScopedCandidate {
    key: u64,
    score: f32,
}

// Reverse score ordering so the heap head is the worst retained candidate.
impl PartialEq for ScopedCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.score.to_bits() == other.score.to_bits()
    }
}
impl Eq for ScopedCandidate {}
impl PartialOrd for ScopedCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}
impl Ord for ScopedCandidate {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.key.cmp(&other.key))
    }
}

/// Reusable scratch buffers for lock-free full-precision vector rescoring,
/// avoiding a heap allocation per candidate across `top_k * rescore_factor`.
pub(super) struct RescoreScratch {
    full_vector: Vec<f32>,
    full_vector_bytes: Vec<u8>,
}

impl RescoreScratch {
    pub(super) fn new(dimension: usize) -> Self {
        Self {
            full_vector: vec![0.0f32; dimension],
            full_vector_bytes: vec![0u8; dimension.saturating_mul(4)],
        }
    }
}

/// Document-level scope applied during vector retrieval.
#[derive(Debug, Clone, Copy)]
pub(super) enum DocumentScope<'a> {
    Allow(&'a HashSet<String>),
    Deny(&'a HashSet<String>),
}

impl<'a> DocumentScope<'a> {
    pub(super) fn allows(self, document_id: &str) -> bool {
        match self {
            Self::Allow(allowed) => allowed.contains(document_id),
            Self::Deny(denied) => !denied.contains(document_id),
        }
    }
}

impl USearchVectorIndex {
    /// Count of vectors in `state` eligible under `scope`.
    pub(super) fn eligible_count(
        &self,
        state: &KeyState,
        scope: Option<DocumentScope<'_>>,
    ) -> usize {
        let index_size = self.index.size();
        match scope {
            None => index_size,
            Some(DocumentScope::Allow(allowed)) => allowed
                .iter()
                .filter_map(|document_id| state.document_to_keys.get(document_id.as_str()))
                .map(HashSet::len)
                .sum::<usize>(),
            Some(DocumentScope::Deny(denied)) => {
                let denied_keys = denied
                    .iter()
                    .filter_map(|document_id| state.document_to_keys.get(document_id.as_str()))
                    .map(HashSet::len)
                    .sum::<usize>();
                index_size.saturating_sub(denied_keys)
            }
        }
    }

    /// The `count` stored vectors nearest to `query`, nearest first, as
    /// parallel key and distance lists, plus whether the returned scores are
    /// already exact full-precision cosines.
    ///
    /// For an unscoped query, an index up to `exact_search_max`
    /// (`EXACT_SEARCH_MAX_VECTORS` outside tests) is scanned exactly via
    /// USearch; past that size the HNSW graph answers. For a scoped query,
    /// when the eligible in-scope vector count is at most `exact_search_max`,
    /// [`Self::exact_filtered`] scores only the in-scope vectors directly
    /// (against full-precision vectors when available); past that count the
    /// HNSW graph answers via `filtered_search`, running the scope as a direct
    /// `key_to_document` lookup inside the traversal (one integer lookup plus
    /// a scope check per visited node, with no per-query allocation). The
    /// predicate must not panic because USearch calls it through an `extern "C"`
    /// trampoline.
    pub(super) fn nearest(
        &self,
        state: &KeyState,
        query: &[f32],
        count: usize,
        scope: Option<DocumentScope<'_>>,
        full_query: &[f32],
    ) -> Result<(Vec<u64>, Vec<f32>, bool)> {
        let failed = |e| AppError::InternalError(format!("USearch search failed: {}", e));

        let index_size = self.index.size();
        if let Some(scope) = scope {
            let eligible = self.eligible_count(state, Some(scope));
            if eligible <= self.exact_search_max {
                let (keys, distances) =
                    self.exact_filtered(state, query, full_query, count.min(eligible), scope)?;
                return Ok((keys, distances, true));
            }
            // `eligible > exact_search_max` implies `index_size > exact_search_max`,
            // so walk the HNSW graph directly using `key_to_document` without
            // allocating an O(|scope|) HashSet on every query. Unattributed keys
            // fail closed under both Allow and Deny.
            let matches = self
                .index
                .filtered_search(query, count, |key| {
                    state
                        .key_to_document
                        .get(&key)
                        .is_some_and(|doc_id| scope.allows(doc_id.as_ref()))
                })
                .map_err(failed)?;
            return Ok((matches.keys, matches.distances, false));
        }

        if index_size <= self.exact_search_max {
            let matches = self.index.exact_search(query, count).map_err(failed)?;
            return Ok((matches.keys, matches.distances, false));
        }

        let matches = self.index.search(query, count).map_err(failed)?;
        Ok((matches.keys, matches.distances, false))
    }

    /// Exact-score only vectors permitted by `scope` and retain at most `count`.
    pub(super) fn exact_filtered(
        &self,
        state: &KeyState,
        query: &[f32],
        full_query: &[f32],
        count: usize,
        scope: DocumentScope<'_>,
    ) -> Result<(Vec<u64>, Vec<f32>)> {
        if count == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut best = BinaryHeap::with_capacity(count);
        let mut projected_vector = vec![0.0f32; query.len()];
        let mut full_vector = vec![0.0f32; full_query.len()];
        let mut full_vector_bytes = vec![0u8; full_query.len().saturating_mul(4)];
        match scope {
            DocumentScope::Allow(allowed) => {
                for document_id in allowed {
                    let Some(keys) = state.document_to_keys.get(document_id.as_str()) else {
                        continue;
                    };
                    for &key in keys {
                        self.consider_exact_key(
                            key,
                            query,
                            full_query,
                            count,
                            &mut best,
                            &mut projected_vector,
                            &mut full_vector,
                            &mut full_vector_bytes,
                        )?;
                    }
                }
            }
            DocumentScope::Deny(denied) => {
                for (&key, document_id) in &state.key_to_document {
                    if denied.contains(document_id.as_ref()) {
                        continue;
                    }
                    self.consider_exact_key(
                        key,
                        query,
                        full_query,
                        count,
                        &mut best,
                        &mut projected_vector,
                        &mut full_vector,
                        &mut full_vector_bytes,
                    )?;
                }
            }
        }
        let mut best = best.into_vec();
        best.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left.key.cmp(&right.key))
        });
        Ok(best
            .into_iter()
            .map(|candidate| (candidate.key, 1.0 - candidate.score))
            .unzip())
    }

    #[allow(clippy::too_many_arguments)]
    fn consider_exact_key(
        &self,
        key: u64,
        query: &[f32],
        full_query: &[f32],
        count: usize,
        best: &mut BinaryHeap<ScopedCandidate>,
        projected_vector: &mut [f32],
        full_vector: &mut [f32],
        full_vector_bytes: &mut [u8],
    ) -> Result<()> {
        let failed = |e| AppError::InternalError(format!("USearch vector lookup failed: {e}"));
        #[cfg(test)]
        self.exact_scope_scored.fetch_add(1, Ordering::Relaxed);
        let has_full_vector = self
            .rescore
            .as_ref()
            .is_some_and(|full_vectors| full_vectors.get_into(key, full_vector, full_vector_bytes));
        let similarity = if has_full_vector {
            cosine_similarity_simd(full_query, full_vector)
        } else {
            let found = self.index.get(key, projected_vector).map_err(failed)?;
            if found == 0 {
                return Ok(());
            }
            cosine_similarity_simd(query, projected_vector)
        };
        if !similarity.is_finite() {
            return Ok(());
        }
        let candidate = ScopedCandidate {
            key,
            score: similarity,
        };
        if best.len() < count {
            best.push(candidate);
        } else if best.peek().is_some_and(|worst| candidate < *worst) {
            best.pop();
            best.push(candidate);
        }
        Ok(())
    }

    /// Candidates to ask USearch for when `top_k` results are wanted.
    ///
    /// With compression on, the ANN ordering is computed over truncated and
    /// usually quantized vectors, so the true top-k is a *subset* of a wider
    /// window. Over-fetching by `rescore_factor` and re-ranking exactly is what
    /// buys back the accuracy the smaller vectors gave up.
    pub(super) fn candidate_window(&self, top_k: usize, index_size: usize) -> usize {
        if !self.compression.is_active() {
            return top_k.min(index_size);
        }
        top_k
            .saturating_mul(self.compression.rescore_factor())
            .min(index_size)
    }

    /// Score actually reported for a candidate, reusing caller-owned scratch
    /// buffers to avoid a heap allocation per candidate during rescoring.
    pub(super) fn candidate_similarity_into(
        &self,
        key: u64,
        query: &[f32],
        approximate_distance: f32,
        scratch: &mut RescoreScratch,
    ) -> f32 {
        let approximate = 1.0 - approximate_distance;
        let Some(store) = self.rescore.as_ref() else {
            return approximate;
        };
        if store.get_into(
            key,
            &mut scratch.full_vector,
            &mut scratch.full_vector_bytes,
        ) {
            cosine_similarity_simd(query, &scratch.full_vector)
        } else {
            tracing::debug!(key, "no full vector to rescore against; using ANN score");
            approximate
        }
    }

    /// Order results by descending score. Only meaningful after rescoring —
    /// USearch already returns its own matches sorted. Non-finite scores (such
    /// as a NaN distance from a zero vector) sort below every finite hit.
    pub(super) fn sort_by_score_desc<T>(results: &mut [T], score: impl Fn(&T) -> f32) {
        let finite_or_floor = |item: &T| {
            let s = score(item);
            if s.is_finite() {
                s
            } else {
                f32::NEG_INFINITY
            }
        };
        results.sort_by(|a, b| finite_or_floor(b).total_cmp(&finite_or_floor(a)));
    }
}
