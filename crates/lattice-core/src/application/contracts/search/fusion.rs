//! Retrieval branch fusion: weighted reciprocal-rank fusion and score-aware
//! adaptive variants.
//!
//! [`ReciprocalRankFusion`] is the shared rank-only primitive used by
//! conversation-memory recall, chat's two-pass merge, and any caller fusing
//! lists whose scores cannot be meaningfully normalized (such as cross-encoder
//! relevance mixed with earlier RRF weights).
//!
//! [`fuse_scored`] builds on it for hybrid library and passage-index search
//! ([`FusionStrategy`]): callers pass each branch's scores alongside its
//! theoretical score floor so per-query score dispersion (NQC) can modulate
//! branch weights, or combine TMM-normalized scores directly (`TM2C2`).
//!
//! The lesson reference collection's merge is deliberately not fusion: its
//! library and keyword lists come from disjoint sources, so there is no
//! agreement to reward, and it interleaves them with equal shares.
//!
//! Ids are generic: callers fuse `String` chunk ids, `i64` row ids or anything
//! else that is `Eq + Hash + Clone + Ord` (the order is the tie-break) without
//! converting them.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

mod convex;
pub use convex::{fuse_scored, FusionStrategy, ScoredBranch, ScoredEntry};

/// Ranked lists taken one rank at a time, in the order the lists are given,
/// each id kept where it first appears. No score and no agreement counts.
pub fn interleave_unique<Id: Eq + Hash + Clone>(lists: Vec<Vec<Id>>) -> Vec<Id> {
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for rank in 0..longest {
        for list in &lists {
            if let Some(id) = list.get(rank) {
                if seen.insert(id.clone()) {
                    merged.push(id.clone());
                }
            }
        }
    }
    merged
}

/// One branch's ranked ids and the weight its ranks carry in rank-only fusion.
///
/// Only rank is fused here; callers that want score-distribution-adaptive
/// weights or score-based combination pass [`ScoredBranch`] to [`fuse_scored`].
#[derive(Debug, Clone)]
pub struct WeightedRanking<Id> {
    pub weight: f32,
    pub ids: Vec<Id>,
}

impl<Id> WeightedRanking<Id> {
    pub fn new(weight: f32, ids: Vec<Id>) -> Self {
        Self { weight, ids }
    }
}

#[derive(Debug, Clone)]
pub struct FusionResult<Id> {
    pub id: Id,
    pub score: f32,
    /// The rank this id held in each branch, in the order the branches were
    /// passed; `None` where that branch did not return it. Kept for
    /// diagnostics — it is what tells a regression in one branch apart from a
    /// regression in the fusion.
    pub branch_ranks: Vec<Option<usize>>,
}

impl<Id> FusionResult<Id> {
    pub fn branch_rank(&self, branch: usize) -> Option<usize> {
        self.branch_ranks.get(branch).copied().flatten()
    }
}

pub struct ReciprocalRankFusion {
    k: f32,
}

impl ReciprocalRankFusion {
    pub fn new(k: f32) -> Self {
        Self { k }
    }

    /// What one ranked entry adds to its fused score: `weight / (k + rank + 1)`
    /// for a zero-based `rank`. [`Self::fuse_ranked`] sums these per id.
    fn contribution(&self, weight: f32, rank: usize) -> f32 {
        weight / (self.k + (rank as f32) + 1.0)
    }

    /// Fuse any number of weighted ranked branches.
    ///
    /// Plain RRF at a large `k` is nearly flat: a passage found at rank 7 by one
    /// branch and rank 25 by the other outscores a passage one branch put
    /// first and the other never saw at all (`1/67 + 1/85 > 1/61`). On a
    /// corpus where the branches disagree — a query in one language over a
    /// passage in another, which only the vector branch can match — that
    /// buries the single confident hit under lexical near-misses. Weights let
    /// the caller trust one branch more without abandoning rank fusion; equal
    /// weights of `1.0` reproduce unweighted RRF exactly.
    ///
    /// An id repeated inside one branch counts once, at its best rank.
    /// Ties break on id, so the same branches always fuse to the same order.
    pub fn fuse_ranked<Id>(&self, branches: Vec<WeightedRanking<Id>>) -> Vec<FusionResult<Id>>
    where
        Id: Eq + Hash + Clone + Ord,
    {
        let branch_count = branches.len();
        let mut scores: HashMap<Id, (f32, Vec<Option<usize>>)> = HashMap::new();

        for (branch_index, branch) in branches.into_iter().enumerate() {
            let mut seen = HashSet::new();
            for (rank, id) in branch.ids.into_iter().enumerate() {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let contribution = self.contribution(branch.weight, rank);
                let entry = scores
                    .entry(id)
                    .or_insert_with(|| (0.0, vec![None; branch_count]));
                entry.0 += contribution;
                if let Some(slot) = entry.1.get_mut(branch_index) {
                    *slot = Some(rank);
                }
            }
        }

        let mut results: Vec<FusionResult<Id>> = scores
            .into_iter()
            .map(|(id, (score, branch_ranks))| FusionResult {
                id,
                score,
                branch_ranks,
            })
            .collect();

        let finite_score = |score: f32| {
            if score.is_finite() {
                score
            } else {
                f32::NEG_INFINITY
            }
        };
        results.sort_by(|a, b| {
            finite_score(b.score)
                .total_cmp(&finite_score(a.score))
                .then_with(|| a.id.cmp(&b.id))
        });

        results
    }
}

#[cfg(test)]
mod tests;
