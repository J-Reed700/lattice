//! Bounded semantic transcript recall, fused with lexical and exact matches.
use super::ConversationRepository;
use lattice_core::application::contracts::search::{ReciprocalRankFusion, WeightedRanking};
use lattice_core::application::ports::conversation_memory::{RecallCandidate, RecallCandidates};
use lattice_core::shared::constants::{
    DEFAULT_KEYWORD_FUSION_WEIGHT, DEFAULT_RRF_K, DEFAULT_VECTOR_FUSION_WEIGHT,
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::embedding_encoding::decode_embedding_into;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::Arc;

#[derive(sqlx::FromRow)]
struct VectorScanRow {
    message_id: String,
    sequence: i64,
    embedding: Vec<u8>,
}

/// Min-heap wrapper ordering the *worst* retained hit at the top so a 64 MiB
/// scan page never retains more than `limit` candidate identifiers in RAM.
struct ScoredRow {
    message_id: String,
    sequence: i64,
    score: f32,
}

impl PartialEq for ScoredRow {
    fn eq(&self, other: &Self) -> bool {
        self.score.to_bits() == other.score.to_bits() && self.sequence == other.sequence
    }
}
impl Eq for ScoredRow {}
impl PartialOrd for ScoredRow {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for ScoredRow {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.sequence.cmp(&other.sequence))
    }
}

fn push_bounded(best: &mut BinaryHeap<ScoredRow>, candidate: ScoredRow, limit: usize) {
    if best.len() < limit {
        best.push(candidate);
    } else if best.peek().is_some_and(|worst| candidate < *worst) {
        best.pop();
        best.push(candidate);
    }
}

fn score_page(
    rows: Vec<VectorScanRow>,
    query: &[f32],
    query_norm: f32,
    limit: usize,
) -> (Option<i64>, Vec<ScoredRow>) {
    let mut min_sequence: Option<i64> = None;
    let mut stored = Vec::with_capacity(query.len());
    let mut page_best: BinaryHeap<ScoredRow> = BinaryHeap::with_capacity(limit.saturating_add(1));
    for row in rows {
        min_sequence = Some(min_sequence.map_or(row.sequence, |prev| prev.min(row.sequence)));
        if decode_embedding_into(&row.embedding, &mut stored).is_err() {
            continue;
        }
        let Some(score) = cosine_with_query_norm(query, query_norm, &stored) else {
            continue;
        };
        if score <= 0.0 {
            continue;
        }
        push_bounded(
            &mut page_best,
            ScoredRow {
                message_id: row.message_id,
                sequence: row.sequence,
                score,
            },
            limit,
        );
    }
    (min_sequence, page_best.into_vec())
}

impl ConversationRepository {
    pub(super) async fn search_memory_hybrid(
        &self,
        conversation: &str,
        query: &str,
        exact: &[String],
        limit: usize,
    ) -> Result<RecallCandidates> {
        let mut lexical = self
            .search_memory_source_messages(conversation, query, exact, limit)
            .await?;
        if limit == 0 {
            return Ok(lexical);
        }
        let Some(embedder) = &self.memory_embedding else {
            return Ok(lexical);
        };
        let query: String = query.chars().take(2048).collect();
        let Some((query_vec, query_norm)) = (match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            embedder.embed_query(&query),
        )
        .await
        {
            Ok(Ok(vector)) => validate_query_norm(&vector).map(|norm| (Arc::new(vector), norm)),
            _ => None,
        }) else {
            lexical.index_error = Some("semantic_query_unavailable".into());
            return Ok(lexical);
        };
        // Hydrate only live, byte-identical sources. Model identity and dimension
        // prevent comparing vectors from different embedding spaces. Every
        // vector is scored, newest first, a page at a time: a page is sized so
        // its vectors stay within a fixed amount of memory, only the best
        // `limit` message IDs are carried between pages, and message excerpts
        // are fetched only for the final top-`limit` winners.
        let page = (SCAN_PAGE_BYTES / (query_vec.len().max(1) * 4)).max(1);
        let mut before = i64::MAX;
        let mut best: BinaryHeap<ScoredRow> = BinaryHeap::with_capacity(limit.saturating_add(1));
        let Ok(mut tx) = self.db.begin_read().await else {
            lexical.index_error = Some("semantic_index_unavailable".into());
            return Ok(lexical);
        };
        loop {
            let rows = sqlx::query_as::<_, VectorScanRow>("SELECT m.id AS message_id, m.sequence, v.embedding FROM conversation_memory_vectors v JOIN conversation_messages m ON m.id=v.message_id AND m.conversation_id=v.conversation_id WHERE m.conversation_id=? AND v.embedding_model=? AND v.dimension=? AND v.content=m.content AND (m.role='user' OR m.status='completed') AND m.sequence < ? ORDER BY m.sequence DESC LIMIT ?")
                .bind(conversation).bind(embedder.model_identity()).bind(query_vec.len() as i64).bind(before).bind(page as i64).fetch_all(&mut *tx).await;
            let rows = match rows {
                Ok(rows) => rows,
                Err(_) => {
                    lexical.index_error = Some("semantic_index_unavailable".into());
                    return Ok(lexical);
                }
            };
            lexical.semantic_ran = true;
            let read = rows.len();
            if read == 0 {
                break;
            }
            let query_for_page = Arc::clone(&query_vec);
            let scored = tokio::task::spawn_blocking(move || {
                score_page(rows, &query_for_page, query_norm, limit)
            })
            .await;
            let (min_sequence, page_winners) = match scored {
                Ok(result) => result,
                Err(_) => {
                    lexical.index_error = Some("semantic_index_unavailable".into());
                    return Ok(lexical);
                }
            };
            if let Some(min_seq) = min_sequence {
                before = before.min(min_seq);
            }
            for candidate in page_winners {
                push_bounded(&mut best, candidate, limit);
            }
            if read < page {
                break;
            }
        }
        let mut ranked: Vec<ScoredRow> = best.into_vec();
        ranked.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.sequence.cmp(&b.sequence))
        });
        ranked.truncate(limit);

        let mut semantic = Vec::with_capacity(ranked.len());
        if !ranked.is_empty() {
            #[derive(sqlx::FromRow)]
            struct HydratedRow {
                message_id: String,
                role: String,
                content: String,
            }
            let winner_ids: Vec<&str> = ranked.iter().map(|r| r.message_id.as_str()).collect();
            let ids_json = serde_json::to_string(&winner_ids)?;
            let hydrated_rows = sqlx::query_as::<_, HydratedRow>(
                "SELECT id AS message_id, role, substr(content, 1, 2400) AS content \
                 FROM conversation_messages \
                 WHERE conversation_id = ? AND id IN (SELECT value FROM json_each(?))",
            )
            .bind(conversation)
            .bind(ids_json)
            .fetch_all(&mut *tx)
            .await;
            let hydrated_rows = match hydrated_rows {
                Ok(rows) => rows,
                Err(_) => {
                    lexical.index_error = Some("semantic_index_unavailable".into());
                    return Ok(lexical);
                }
            };
            let mut by_id: HashMap<String, (String, String)> = hydrated_rows
                .into_iter()
                .map(|row| (row.message_id, (row.role, row.content)))
                .collect();
            for winner in ranked {
                let Some((role, content)) = by_id.remove(&winner.message_id) else {
                    continue;
                };
                semantic.push(RecallCandidate {
                    message_id: winner.message_id,
                    sequence: winner.sequence,
                    role: role.parse()?,
                    excerpt: content,
                    score: winner.score,
                    exact_identifier: false,
                    similarity: Some(winner.score),
                });
            }
        }
        tx.commit().await?;
        lexical.candidates = fuse(lexical.candidates, semantic, limit);
        Ok(lexical)
    }
}

/// Memory one page of stored vectors may occupy while it is scored.
const SCAN_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// Validates that `query` is non-empty, finite, and has a finite non-zero L2 norm.
fn validate_query_norm(query: &[f32]) -> Option<f32> {
    if query.is_empty() {
        return None;
    }
    let mut norm_sq = 0.0f32;
    for &v in query {
        norm_sq += v * v;
    }
    if norm_sq == 0.0 || !norm_sq.is_finite() {
        return None;
    }
    let norm = norm_sq.sqrt();
    if norm == 0.0 || !norm.is_finite() {
        return None;
    }
    Some(norm)
}

/// Single-pass cosine similarity when `query` has already been validated as
/// non-empty, finite, and non-zero with L2 norm `query_norm`.
fn cosine_with_query_norm(query: &[f32], query_norm: f32, stored: &[f32]) -> Option<f32> {
    if query.len() != stored.len() || stored.is_empty() {
        return None;
    }
    let mut dot = 0.0f32;
    let mut stored_norm_sq = 0.0f32;
    for (&q, &s) in query.iter().zip(stored.iter()) {
        dot += q * s;
        stored_norm_sq += s * s;
    }
    if stored_norm_sq == 0.0 || !stored_norm_sq.is_finite() {
        return None;
    }
    let stored_norm = stored_norm_sq.sqrt();
    let denom = query_norm * stored_norm;
    if denom == 0.0 || !denom.is_finite() {
        return None;
    }
    let sim = dot / denom;
    sim.is_finite().then_some(sim)
}

/// Cosine similarity assuming `query` was already validated as non-empty,
/// finite, and non-zero.
pub(super) fn cosine_finite_query(query: &[f32], stored: &[f32]) -> Option<f32> {
    let query_norm = validate_query_norm(query)?;
    cosine_with_query_norm(query, query_norm, stored)
}

/// Lexical and semantic recall fused by the app's one reciprocal rank fusion,
/// at the library search's constant, with semantic carrying the vector weight
/// and lexical the keyword weight. Exact-identifier hits still come first;
/// equal scores fall back to transcript order. A message both modes found
/// keeps its lexical record, which is the one that can carry
/// `exact_identifier`, with the semantic record's similarity.
fn fuse(
    lexical: Vec<RecallCandidate>,
    semantic: Vec<RecallCandidate>,
    limit: usize,
) -> Vec<RecallCandidate> {
    let ids = |branch: &[RecallCandidate]| -> Vec<String> {
        branch.iter().map(|hit| hit.message_id.clone()).collect()
    };
    let rankings = vec![
        WeightedRanking::new(DEFAULT_KEYWORD_FUSION_WEIGHT, ids(&lexical)),
        WeightedRanking::new(DEFAULT_VECTOR_FUSION_WEIGHT, ids(&semantic)),
    ];
    let mut records: HashMap<String, RecallCandidate> = HashMap::new();
    for hit in lexical.into_iter().chain(semantic) {
        let similarity = hit.similarity;
        records
            .entry(hit.message_id.clone())
            .and_modify(|kept| kept.similarity = kept.similarity.or(similarity))
            .or_insert(hit);
    }
    let mut hits: Vec<RecallCandidate> = ReciprocalRankFusion::new(DEFAULT_RRF_K)
        .fuse_ranked(rankings)
        .into_iter()
        .filter_map(|fused| {
            let mut hit = records.remove(&fused.id)?;
            hit.score = fused.score;
            Some(hit)
        })
        .collect();
    hits.sort_by(|a, b| {
        b.exact_identifier
            .cmp(&a.exact_identifier)
            .then(b.score.total_cmp(&a.score))
            .then(a.sequence.cmp(&b.sequence))
    });
    hits.truncate(limit);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incompatible_or_corrupt_vectors_are_not_evidence() {
        assert_eq!(cosine_finite_query(&[1.0], &[1.0, 0.0]), None);
        assert_eq!(cosine_finite_query(&[1.0], &[0.0]), None);
        assert_eq!(cosine_finite_query(&[1.0], &[f32::NAN]), None);
        assert_eq!(cosine_finite_query(&[1.0], &[f32::INFINITY]), None);
        assert_eq!(cosine_finite_query(&[1.0], &[f32::NEG_INFINITY]), None);
        assert_eq!(cosine_finite_query(&[0.0], &[1.0]), None);
        assert_eq!(cosine_finite_query(&[f32::NAN], &[1.0]), None);
        assert_eq!(cosine_finite_query(&[1.0, 0.0], &[0.0, 1.0]), Some(0.0));
        assert_eq!(cosine_finite_query(&[1.0, 0.0], &[1.0, 0.0]), Some(1.0));
    }

    fn hit(id: &str, sequence: i64, exact_identifier: bool) -> RecallCandidate {
        RecallCandidate {
            message_id: id.into(),
            sequence,
            role: lattice_core::domain::conversation::memory::SourceRole::User,
            excerpt: id.into(),
            score: 0.0,
            exact_identifier,
            similarity: None,
        }
    }

    /// Recall fuses at the library search's constant and weights: a message only
    /// semantic recall found, first, beats one both modes ranked seventh. An
    /// exact-identifier hit still leads whatever its fused score.
    #[test]
    fn recall_fuses_at_the_shared_constant_and_weights() {
        let mut lexical = vec![hit("exact", 50, true)];
        lexical.extend((1..=5).map(|i| hit(&format!("lex{i}"), i, false)));
        lexical.push(hit("both", 7, false));
        let mut semantic = vec![hit("meaning", 40, false)];
        semantic.extend((1..=5).map(|i| hit(&format!("sem{i}"), 10 + i, false)));
        semantic.push(hit("both", 7, false));
        // Found by both modes, it keeps the lexical record and its flag.
        semantic.push(RecallCandidate {
            similarity: Some(0.8),
            ..hit("exact", 50, false)
        });

        let fused = fuse(lexical, semantic, 20);
        let order: Vec<&str> = fused.iter().map(|h| h.message_id.as_str()).collect();
        assert_eq!(order[..2], ["exact", "meaning"], "{order:?}");
        assert!(fused[0].exact_identifier);
        assert_eq!(fused[0].similarity, Some(0.8));
        let position = |id: &str| order.iter().position(|m| *m == id);
        assert!(position("meaning") < position("both"), "{order:?}");
        let both = fused.iter().find(|h| h.message_id == "both").unwrap();
        assert!((both.score - 1.0 / 17.0).abs() < 1e-6);
        assert_eq!(fused.iter().filter(|h| h.message_id == "both").count(), 1);
    }
}
