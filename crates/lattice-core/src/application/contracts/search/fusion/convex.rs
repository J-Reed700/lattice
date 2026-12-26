//! Score-aware and score-distribution-adaptive hybrid retrieval fusion.
//!
//! Implements two peer-reviewed fusion primitives alongside
//! [`super::ReciprocalRankFusion`]:
//!
//! 1. **Theoretical Min-Max Convex Combination (`TM2C2`)** — Bruch, Gai & Ingber
//!    (*ACM Transactions on Information Systems*, 2023, "An Analysis of Fusion
//!    Functions for Hybrid Retrieval"): normalizes each branch against its
//!    theoretical score floor (`0.0` for BM25 and positive-floored cosine
//!    similarity) and observed maximum, then interpolates by branch weight.
//! 2. **Normalized Query Commitment (`NQC`) Weight Modulation** — Shtok, Kurland
//!    & Carmel (*ACM TOIS*, 2012): measures each branch's top-window score
//!    dispersion (standard deviation of TMM-normalized scores). A sharp lexical
//!    peak (e.g. an exact identifier like `TCK-4246`) paired with a flat dense
//!    distractor pool automatically increases the lexical branch's share; a
//!    flat noisy lexical pool paired with a confident semantic peak preserves
//!    the dense branch's lead.

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::hash::Hash;

use super::{FusionResult, ReciprocalRankFusion, WeightedRanking};
use crate::shared::constants::DEFAULT_RRF_K;

/// Number of leading entries inspected when estimating a branch's score
/// dispersion (NQC). Keeps dispersion focused on the top candidate band rather
/// than the long tail.
const NQC_WINDOW: usize = 10;

/// Smoothing floor added to a branch's score dispersion before modulating its
/// prior weight. Prevents a flat branch from collapsing to zero weight.
const NQC_SMOOTHING_FLOOR: f32 = 0.08;

/// Exponent applied to `(NQC_SMOOTHING_FLOOR + dispersion)` when modulating
/// prior weights. Sub-linear (`0.75`) so extreme single-query outliers cannot
/// hijack fusion.
const NQC_EXPONENT: f32 = 0.75;

/// Assumed dispersion for a single-entry branch (one unique match with zero
/// competitors has high selectivity, comparable to a sharp multi-hit peak).
const SINGLE_HIT_DISPERSION: f32 = 0.25;

/// Strategy used to combine multiple retrieval branches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FusionStrategy {
    /// Weighted reciprocal-rank fusion (`weight / (k + rank + 1)`).
    ReciprocalRank { k: f32 },
    /// Weighted reciprocal-rank fusion whose per-query branch weights are
    /// modulated by each branch's top-window score dispersion (NQC).
    AdaptiveReciprocalRank { k: f32 },
    /// Convex combination over Theoretical Min-Max (`TM2C2`) normalized scores.
    ConvexCombination,
    /// `TM2C2` convex combination with NQC score-dispersion weight modulation.
    AdaptiveConvexCombination,
}

impl Default for FusionStrategy {
    fn default() -> Self {
        Self::AdaptiveReciprocalRank { k: DEFAULT_RRF_K }
    }
}

impl FusionStrategy {
    /// Return a copy of this strategy with `k` applied when it is a
    /// reciprocal-rank variant; score-based strategies are unchanged.
    #[must_use]
    pub fn with_rrf_k(self, k: f32) -> Self {
        match self {
            Self::ReciprocalRank { .. } => Self::ReciprocalRank { k },
            Self::AdaptiveReciprocalRank { .. } => Self::AdaptiveReciprocalRank { k },
            other => other,
        }
    }
}

/// One scored candidate inside a retrieval branch.
#[derive(Debug, Clone)]
pub struct ScoredEntry<Id> {
    pub id: Id,
    pub score: f32,
}

impl<Id> ScoredEntry<Id> {
    pub fn new(id: Id, score: f32) -> Self {
        Self { id, score }
    }
}

/// One retrieval branch carrying both its prior weight and its per-entry scores.
#[derive(Debug, Clone)]
pub struct ScoredBranch<Id> {
    pub weight: f32,
    /// Theoretical minimum of this branch's scoring function (for example the
    /// branch's configured cosine floor for dense search, or `0.0` for BM25).
    pub theoretical_min: f32,
    pub entries: Vec<ScoredEntry<Id>>,
}

impl<Id> ScoredBranch<Id> {
    pub fn new(weight: f32, theoretical_min: f32, entries: Vec<ScoredEntry<Id>>) -> Self {
        Self {
            weight,
            theoretical_min,
            entries,
        }
    }
}

/// Deduplicated branch entries paired with their original rank and TMM
/// normalized score in `[0.0, 1.0]`.
type NormalizedBranch<Id> = Vec<(Id, usize, f32)>;

/// Compute Theoretical Min-Max (`φ_tmm`) normalized scores in `[0.0, 1.0]` for
/// deduplicated branch entries, preserving input order (best score wins on
/// duplicate ids).
fn tmm_normalize<Id>(branch: &ScoredBranch<Id>) -> NormalizedBranch<Id>
where
    Id: Eq + Hash + Clone,
{
    let mut index_by_id: HashMap<&Id, usize> = HashMap::with_capacity(branch.entries.len());
    let mut entries: Vec<(Id, usize, f32)> = Vec::with_capacity(branch.entries.len());

    for (rank, entry) in branch.entries.iter().enumerate() {
        let score = if entry.score.is_finite() {
            entry.score
        } else {
            branch.theoretical_min
        };
        match index_by_id.entry(&entry.id) {
            Entry::Vacant(vacant) => {
                vacant.insert(entries.len());
                entries.push((entry.id.clone(), rank, score));
            }
            Entry::Occupied(occupied) => {
                if let Some((_, _, existing)) = entries.get_mut(*occupied.get()) {
                    if score > *existing {
                        *existing = score;
                    }
                }
            }
        }
    }

    let observed_max = entries
        .iter()
        .map(|(_, _, score)| *score)
        .fold(f32::NEG_INFINITY, f32::max);
    let denom = observed_max - branch.theoretical_min;

    for (_, _, raw) in &mut entries {
        *raw = if denom > f32::EPSILON {
            ((*raw - branch.theoretical_min) / denom).clamp(0.0, 1.0)
        } else if *raw > branch.theoretical_min {
            1.0
        } else {
            0.0
        };
    }

    entries
}

/// Top-window score dispersion (NQC-inspired standard deviation over TMM
/// normalized scores in `[0, 1]`).
fn top_window_dispersion<Id>(normalized: &[(Id, usize, f32)]) -> f32 {
    if normalized.is_empty() {
        return 0.0;
    }
    if normalized.len() == 1 {
        return SINGLE_HIT_DISPERSION;
    }
    let window = normalized.len().min(NQC_WINDOW);
    let mean = normalized
        .iter()
        .take(window)
        .map(|(_, _, s)| *s)
        .sum::<f32>()
        / (window as f32);
    let variance = normalized
        .iter()
        .take(window)
        .map(|(_, _, s)| {
            let d = *s - mean;
            d * d
        })
        .sum::<f32>()
        / (window as f32);
    variance.sqrt()
}

/// Normalize branch scores via TMM and compute either static or NQC-modulated
/// weights preserving the sum of prior weights.
fn prepare_weighted_branches<Id>(
    branches: &[ScoredBranch<Id>],
    adaptive: bool,
) -> (Vec<NormalizedBranch<Id>>, Vec<f32>)
where
    Id: Eq + Hash + Clone,
{
    let priors: Vec<f32> = branches.iter().map(|b| b.weight.max(0.0)).collect();
    let normalized: Vec<NormalizedBranch<Id>> = branches.iter().map(tmm_normalize).collect();
    let weights = if adaptive {
        adaptive_weights(&priors, &normalized)
    } else {
        priors
    };
    (normalized, weights)
}

/// Modulate prior branch weights by each branch's score-distribution
/// dispersion, preserving the sum of prior weights.
fn adaptive_weights<Id>(priors: &[f32], normalized_branches: &[NormalizedBranch<Id>]) -> Vec<f32> {
    let prior_sum: f32 = priors.iter().map(|w| w.max(0.0)).sum();
    let modulated: Vec<f32> = priors
        .iter()
        .zip(normalized_branches.iter())
        .map(|(prior, entries)| {
            let w = prior.max(0.0);
            if w <= f32::EPSILON || entries.is_empty() {
                0.0
            } else {
                let dispersion = top_window_dispersion(entries);
                w * (NQC_SMOOTHING_FLOOR + dispersion).powf(NQC_EXPONENT)
            }
        })
        .collect();
    let mod_sum: f32 = modulated.iter().sum();
    if mod_sum <= f32::EPSILON || prior_sum <= f32::EPSILON {
        return priors.to_vec();
    }
    let scale = prior_sum / mod_sum;
    modulated.into_iter().map(|w| w * scale).collect()
}

fn unit_weights(weights: Vec<f32>) -> Vec<f32> {
    let total: f32 = weights.iter().sum();
    if total > f32::EPSILON {
        weights.into_iter().map(|w| w / total).collect()
    } else {
        weights
    }
}

/// Fuse scored branches using Theoretical Min-Max Convex Combination (`TM2C2`),
/// optionally modulating branch weights by score dispersion (NQC).
fn fuse_convex<Id>(branches: Vec<ScoredBranch<Id>>, adaptive: bool) -> Vec<FusionResult<Id>>
where
    Id: Eq + Hash + Clone + Ord,
{
    let branch_count = branches.len();
    let (normalized, raw_weights) = prepare_weighted_branches(&branches, adaptive);
    let weights = unit_weights(raw_weights);

    let mut scores: HashMap<Id, (f32, usize, Vec<Option<usize>>)> = HashMap::new();
    for (branch_index, (entries, weight)) in normalized.into_iter().zip(weights).enumerate() {
        for (id, rank, norm_score) in entries {
            let entry = scores
                .entry(id)
                .or_insert_with(|| (0.0, rank, vec![None; branch_count]));
            entry.0 += weight * norm_score;
            entry.1 = entry.1.min(rank);
            if let Some(slot) = entry.2.get_mut(branch_index) {
                *slot = Some(rank);
            }
        }
    }

    let mut ranked: Vec<(usize, FusionResult<Id>)> = scores
        .into_iter()
        .map(|(id, (score, best_rank, branch_ranks))| {
            (
                best_rank,
                FusionResult {
                    id,
                    score,
                    branch_ranks,
                },
            )
        })
        .collect();
    let finite_score = |score: f32| {
        if score.is_finite() {
            score
        } else {
            f32::NEG_INFINITY
        }
    };
    ranked.sort_by(|(rank_a, a), (rank_b, b)| {
        finite_score(b.score)
            .total_cmp(&finite_score(a.score))
            .then_with(|| rank_a.cmp(rank_b))
            .then_with(|| a.id.cmp(&b.id))
    });
    ranked.into_iter().map(|(_, res)| res).collect()
}

/// Fuse scored branches using [`FusionStrategy`].
pub fn fuse_scored<Id>(
    strategy: FusionStrategy,
    branches: Vec<ScoredBranch<Id>>,
) -> Vec<FusionResult<Id>>
where
    Id: Eq + Hash + Clone + Ord,
{
    match strategy {
        FusionStrategy::ReciprocalRank { k } => {
            let rankings = branches
                .into_iter()
                .map(|b| {
                    WeightedRanking::new(b.weight, b.entries.into_iter().map(|e| e.id).collect())
                })
                .collect();
            ReciprocalRankFusion::new(k).fuse_ranked(rankings)
        }
        FusionStrategy::AdaptiveReciprocalRank { k } => {
            let (_normalized, weights) = prepare_weighted_branches(&branches, true);
            let rankings = branches
                .into_iter()
                .zip(weights)
                .map(|(b, w)| {
                    WeightedRanking::new(w, b.entries.into_iter().map(|e| e.id).collect())
                })
                .collect();
            ReciprocalRankFusion::new(k).fuse_ranked(rankings)
        }
        FusionStrategy::ConvexCombination => fuse_convex(branches, false),
        FusionStrategy::AdaptiveConvexCombination => fuse_convex(branches, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(weight: f32, items: &[(&str, f32)]) -> ScoredBranch<String> {
        ScoredBranch::new(
            weight,
            0.0,
            items
                .iter()
                .map(|(id, score)| ScoredEntry::new((*id).to_owned(), *score))
                .collect(),
        )
    }

    #[test]
    fn sharp_lexical_peak_beats_flat_dense_distractor_pool() {
        // Dense branch is nearly flat across distractors (0.64..0.60);
        // BM25 has a sharp exact-identifier peak on `exact_id`.
        let dense = branch(
            0.7,
            &[
                ("d1", 0.64),
                ("d2", 0.635),
                ("d3", 0.63),
                ("d4", 0.625),
                ("d5", 0.62),
                ("d6", 0.615),
                ("exact_id", 0.58),
            ],
        );
        let lexical = branch(
            0.3,
            &[
                ("exact_id", 1.0),
                ("other1", 0.18),
                ("other2", 0.15),
                ("other3", 0.14),
                ("other4", 0.12),
                ("other5", 0.10),
            ],
        );

        let adaptive_cc = fuse_scored(
            FusionStrategy::AdaptiveConvexCombination,
            vec![dense.clone(), lexical.clone()],
        );
        assert_eq!(adaptive_cc[0].id, "exact_id");

        let adaptive_rrf = fuse_scored(
            FusionStrategy::AdaptiveReciprocalRank { k: 10.0 },
            vec![dense, lexical],
        );
        assert_eq!(adaptive_rrf[0].id, "exact_id");
    }

    #[test]
    fn confident_dense_match_beats_flat_noisy_bm25_pool() {
        let dense = branch(
            0.7,
            &[
                ("paraphrase", 0.88),
                ("d2", 0.58),
                ("d3", 0.55),
                ("d4", 0.53),
                ("d5", 0.51),
            ],
        );
        let lexical = branch(
            0.3,
            &[
                ("noise1", 1.0),
                ("noise2", 0.97),
                ("noise3", 0.95),
                ("noise4", 0.93),
                ("noise5", 0.91),
            ],
        );

        for strategy in [
            FusionStrategy::ConvexCombination,
            FusionStrategy::AdaptiveConvexCombination,
            FusionStrategy::AdaptiveReciprocalRank { k: 10.0 },
        ] {
            let fused = fuse_scored(strategy, vec![dense.clone(), lexical.clone()]);
            assert_eq!(fused[0].id, "paraphrase", "failed for {strategy:?}");
        }
    }

    #[test]
    fn deterministic_tie_breaking_and_non_finite_safety() {
        let b = branch(1.0, &[("b", f32::NAN), ("a", 0.5), ("c", 0.5)]);
        let fused = fuse_scored(FusionStrategy::ConvexCombination, vec![b]);
        assert_eq!(fused[0].id, "a");
        assert_eq!(fused[1].id, "c");
        assert_eq!(fused[2].id, "b");
        assert!(fused.iter().all(|r| r.score.is_finite()));
    }
}
