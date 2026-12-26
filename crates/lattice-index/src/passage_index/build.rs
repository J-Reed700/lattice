//! Embedding what is new: pending documents' passages in small batches
//! through the model, saves of the vectors file that mark documents
//! embedded, and progress told to the owner as it goes.
//!
//! A document is marked embedded only after a save that holds all of its
//! passages, so a crash costs at most the work since the last save and a
//! resumed build picks up from the store.
//!
//! Every batch waits for its index's turn ([`super::turns`]): while an index
//! ranked above this one embeds, the loop holds where it is and carries on
//! once that run ends.

use super::store::{Passage, PassageStore};
use super::turns::EmbedTurns;
use super::vectors::Vectors;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::shared::{AppError, Result};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// The text a passage is embedded as, from its stored row. A folder embeds
/// what it stored (the line-referenced passage); a course can put the
/// source's title in front, which needs the owner's own lookup.
pub type EmbedText = Arc<dyn Fn(&Passage) -> String + Send + Sync>;

/// Passages per `embed_batch` call: small, so a chat turn's query embedding
/// waits behind at most one batch. Explorer's folder builds have always
/// embedded in batches this size; a course's index embeds the same way.
pub const BATCH_SIZE: usize = 16;

/// Minimum passages embedded between saves of the vectors file, which is what a
/// crash can cost a build. For large indexes, the effective interval scales
/// proportionally (`max(save_every, vectors.count() / 10)`) so full-graph HNSW
/// + keymap checkpoints remain O(N) total disk I/O rather than O(N^2).
pub const SAVE_EVERY: usize = 2_000;

/// Maximum wall-clock time between checkpoints while embedding is making
/// progress, so slow models still persist periodically even on large indexes.
const SAVE_MAX_INTERVAL: Duration = Duration::from_secs(30);

/// Number of pending documents whose passages are fetched per SQLite query.
/// Bounds per-batch memory while avoiding N+1 `passages_of` queries.
const PASSAGE_FETCH_DOCS: usize = 64;

/// Effective passage threshold before the next checkpoint save.
/// Scales proportionally with the current index size (`current_vectors / 10`)
/// while honoring `base_save_every` as the floor.
pub(crate) fn next_save_threshold(base_save_every: usize, current_vectors: usize) -> usize {
    base_save_every.max(1).max(current_vectors / 10)
}

/// How an index embeds: the model, the owner's batch and save sizes, and
/// the turn order every index's embedding follows.
#[derive(Clone)]
pub struct Embedding {
    pub embedder: Arc<dyn EmbeddingPort>,
    /// Passages per `embed_batch` call.
    pub batch_size: usize,
    /// Passages embedded between saves of the vectors file.
    pub save_every: usize,
    pub embed_text: EmbedText,
    pub turns: Arc<EmbedTurns>,
}

/// Embedding's progress, told to the owner as it moves. `embedded` comes
/// after every batch; `saved` after every save that marked documents.
pub trait Progress {
    /// Embedding is about to start on `documents` pending documents. Not
    /// called when nothing is pending.
    fn started(&mut self, documents: usize) {
        let _ = documents;
    }
    /// `count` more passages are in the in-memory vectors.
    fn embedded(&mut self, count: usize);
    /// A save marked `documents` more documents embedded.
    fn saved(&mut self, documents: usize);
    /// Embedding holds (`true`) while an index ranked above this one embeds,
    /// or carries on (`false`).
    fn paused(&mut self, paused: bool) {
        let _ = paused;
    }
}

/// What one round of embedding did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embedded {
    pub passages: usize,
    pub elapsed: Duration,
    /// Stopped by `cancel` before every pending document was embedded.
    pub cancelled: bool,
}

/// The text one passage is embedded as: the owner's text, or its head when
/// that is longer than the model's window.
async fn embeddable(embedding: &Embedding, passage: &Passage) -> Result<String> {
    let text = (embedding.embed_text)(passage);
    let parts = embedding.embedder.window_parts(&text).await?;
    Ok(parts.into_iter().next().map_or(text, |part| part.text))
}

/// Waits for `store`'s turn before a batch, telling `progress` while it
/// holds. `false` when `cancel` fired while it waited.
async fn take_turn(
    embedding: &Embedding,
    store: &PassageStore,
    cancel: &CancellationToken,
    progress: &mut (dyn Progress + Send),
) -> bool {
    if !embedding.turns.behind(store.dir()) {
        return true;
    }
    progress.paused(true);
    let turned = embedding.turns.wait_turn(store.dir(), cancel).await;
    progress.paused(false);
    turned
}

/// Embeds the passages of every document under `prefix` not yet marked
/// embedded, `batch_size` at a time, saving the vectors file every
/// `save_every` passages and once at the end. Each batch takes its turn
/// first.
pub async fn embed_pending(
    store: &PassageStore,
    vectors: &Vectors,
    embedding: &Embedding,
    prefix: &str,
    cancel: &CancellationToken,
    progress: &mut (dyn Progress + Send),
) -> Result<Embedded> {
    let started = Instant::now();
    let pending = store.pending(prefix).await?;
    let mut embedded = Embedded {
        passages: 0,
        elapsed: Duration::ZERO,
        cancelled: false,
    };
    if pending.is_empty() {
        save(store, vectors, &mut Vec::new()).await?;
        embedded.elapsed = started.elapsed();
        return Ok(embedded);
    }
    progress.started(pending.len());
    // Held while this run embeds, waiting included: an index ranked below
    // this one waits for it.
    let _running = embedding.turns.running(store.dir());

    let mut round = Round {
        embedding,
        vectors,
        batch: Vec::new(),
        waiting: HashMap::new(),
        finished: Vec::new(),
    };
    let mut since_save = 0usize;
    let mut last_save = Instant::now();
    'documents: for key_chunk in pending.chunks(PASSAGE_FETCH_DOCS) {
        if cancel.is_cancelled() {
            embedded.cancelled = true;
            break;
        }
        let mut passages_by_doc = store.passages_for_documents(key_chunk).await?;
        for key in key_chunk {
            if cancel.is_cancelled() {
                embedded.cancelled = true;
                break 'documents;
            }
            let passages = passages_by_doc.remove(key).unwrap_or_default();
            if passages.is_empty() {
                round.finished.push(key.clone());
                continue;
            }
            round.waiting.insert(key.clone(), passages.len());
            for passage in passages {
                round.batch.push(passage);
                if round.batch.len() < embedding.batch_size.max(1) {
                    continue;
                }
                if !take_turn(embedding, store, cancel, progress).await {
                    embedded.cancelled = true;
                    break 'documents;
                }
                let count = round.embed_batch().await?;
                embedded.passages += count;
                since_save += count;
                progress.embedded(count);
                let save_threshold = next_save_threshold(embedding.save_every, vectors.count());
                if since_save >= save_threshold
                    || (since_save > 0 && last_save.elapsed() >= SAVE_MAX_INTERVAL)
                {
                    since_save = 0;
                    let marked = save(store, vectors, &mut round.finished).await?;
                    last_save = Instant::now();
                    if marked > 0 {
                        progress.saved(marked);
                    }
                }
                if cancel.is_cancelled() {
                    embedded.cancelled = true;
                    break 'documents;
                }
            }
        }
    }
    if !embedded.cancelled
        && !round.batch.is_empty()
        && !take_turn(embedding, store, cancel, progress).await
    {
        embedded.cancelled = true;
    }
    if !embedded.cancelled {
        let count = round.embed_batch().await?;
        embedded.passages += count;
        if count > 0 {
            progress.embedded(count);
        }
    }
    let marked = save(store, vectors, &mut round.finished).await?;
    if marked > 0 {
        progress.saved(marked);
    }
    embedded.elapsed = started.elapsed();
    Ok(embedded)
}

/// Writes the vectors file, then marks `finished` documents embedded,
/// emptying it. Returns how many it marked.
pub async fn save(
    store: &PassageStore,
    vectors: &Vectors,
    finished: &mut Vec<String>,
) -> Result<usize> {
    vectors.save().await?;
    if finished.is_empty() {
        return Ok(0);
    }
    let marked = std::mem::take(finished);
    store.mark_embedded(&marked).await?;
    Ok(marked.len())
}

/// The batch being filled, and which documents wait on how many passages.
struct Round<'a> {
    embedding: &'a Embedding,
    vectors: &'a Vectors,
    batch: Vec<Passage>,
    waiting: HashMap<String, usize>,
    /// Documents whose last passage is in the in-memory vectors, to be
    /// marked at the next save.
    finished: Vec<String>,
}

impl Round<'_> {
    /// Embeds and publishes the batch, emptying it. Documents whose last
    /// passage was in it move to `finished`. Returns how many passages it
    /// embedded.
    async fn embed_batch(&mut self) -> Result<usize> {
        if self.batch.is_empty() {
            return Ok(0);
        }
        let passages = std::mem::take(&mut self.batch);
        let mut texts = Vec::with_capacity(passages.len());
        for passage in &passages {
            texts.push(embeddable(self.embedding, passage).await?);
        }
        let embeddings = self.embedding.embedder.embed_batch(&texts).await?;
        if embeddings.len() != passages.len() {
            return Err(AppError::EmbeddingFailed {
                reason: format!(
                    "Passage index: {} embeddings came back for {} passages",
                    embeddings.len(),
                    passages.len()
                ),
            });
        }
        let count = passages.len();
        let mut done = Vec::new();
        let entries = passages
            .into_iter()
            .zip(embeddings)
            .map(|(passage, embedding)| {
                if let Some(left) = self.waiting.get_mut(&passage.document) {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        done.push(passage.document.clone());
                    }
                }
                (passage.id, passage.document, embedding)
            })
            .collect();
        let vectors = self.vectors.clone();
        tokio::task::spawn_blocking(move || vectors.add(entries))
            .await
            .map_err(|error| {
                AppError::InternalError(format!("Publishing passage vectors failed: {error}"))
            })??;
        for key in done {
            self.waiting.remove(&key);
            self.finished.push(key);
        }
        // A query embedding from a chat turn gets its turn between batches.
        tokio::task::yield_now().await;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_save_threshold_scales_proportionally_for_large_indexes() {
        assert_eq!(next_save_threshold(2, 4), 2);
        assert_eq!(next_save_threshold(0, 0), 1);
        assert_eq!(next_save_threshold(SAVE_EVERY, 0), SAVE_EVERY);
        assert_eq!(next_save_threshold(SAVE_EVERY, 10_000), SAVE_EVERY);
        assert_eq!(next_save_threshold(SAVE_EVERY, 50_000), 5_000);
        assert_eq!(next_save_threshold(SAVE_EVERY, 100_000), 10_000);
    }
}
