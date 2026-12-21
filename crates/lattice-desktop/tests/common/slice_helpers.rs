//! Shared deterministic test doubles for vertical-slice indexing and search tests.
//!
//! Uses signed feature hashing (Weinberger et al.) so lexically overlapping passages
//! produce high cosine similarity while disjoint passages stay near 0.0 instead of
//! drifting positive in the non-negative orthant.

use async_trait::async_trait;
use lattice_core::application::ports::embedding_port::EmbeddingTextChunk;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::domain::ports::article_archive::{ArticleArchive, SavedArticle};
use lattice_core::shared::error::Result as AppResult;
use std::path::Path;

pub const DEFAULT_EMBEDDING_DIM: usize = 384;

/// Deterministic L2-normalized signed bag-of-words + character 3-gram embedder.
pub struct HashedTextEmbedder {
    dim: usize,
    model_identity: String,
}

impl HashedTextEmbedder {
    pub fn new(dim: usize, model_identity: impl Into<String>) -> Self {
        Self {
            dim,
            model_identity: model_identity.into(),
        }
    }

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn add_signed_bucket(&self, acc: &mut [f32], hash: u64, weight: f32) {
        let idx = (hash as usize) % self.dim;
        let sign = if (hash >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
        if let Some(slot) = acc.get_mut(idx) {
            *slot += sign * weight;
        }
    }

    fn embed_text(&self, text: &str) -> Vec<f32> {
        let mut acc = vec![0.0_f32; self.dim];
        let lower = text.to_lowercase();
        let mut feature_count = 0usize;

        for word in lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() >= 2)
        {
            let h1 = Self::fnv1a_64(word.as_bytes());
            let mut state = h1;
            let h2 = Self::splitmix64(&mut state);
            self.add_signed_bucket(&mut acc, h1, 3.0);
            self.add_signed_bucket(&mut acc, h2, 2.0);
            feature_count += 1;

            let chars: Vec<char> = word.chars().collect();
            if chars.len() >= 3 {
                for gram in chars.windows(3) {
                    let mut buf = String::with_capacity(12);
                    for &ch in gram {
                        buf.push(ch);
                    }
                    let hg = Self::fnv1a_64(buf.as_bytes()) ^ 0xa5a5_5a5a_f0f0_0f0f;
                    self.add_signed_bucket(&mut acc, hg, 0.5);
                }
            }
        }

        let mut jitter_state = Self::fnv1a_64(lower.as_bytes());
        let jitter_scale = if feature_count == 0 {
            1.0_f32
        } else {
            1e-4_f32
        };
        for slot in &mut acc {
            let bits = Self::splitmix64(&mut jitter_state);
            let sign = if (bits & 1) == 0 { 1.0_f32 } else { -1.0_f32 };
            *slot += jitter_scale * sign;
        }

        let norm = acc.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > f32::EPSILON {
            for slot in &mut acc {
                *slot /= norm;
            }
        }
        acc
    }
}

#[async_trait]
impl EmbeddingPort for HashedTextEmbedder {
    async fn embed_single(&self, text: &str) -> AppResult<Vec<f32>> {
        Ok(self.embed_text(text))
    }

    async fn embed_batch(&self, texts: &[String]) -> AppResult<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| self.embed_text(t)).collect())
    }

    async fn split_text(&self, text: &str, _prefix: &str) -> AppResult<Vec<EmbeddingTextChunk>> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![EmbeddingTextChunk {
            text: text.to_owned(),
            start: 0,
            end: text.len(),
            token_count: text.split_whitespace().count(),
        }])
    }

    fn model_identity(&self) -> String {
        self.model_identity.clone()
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    async fn is_ready(&self) -> AppResult<bool> {
        Ok(true)
    }
}

/// No-op web archive adapter for local-file deletion tests.
pub struct NonWebArchive;

#[async_trait]
impl ArticleArchive for NonWebArchive {
    async fn delete_article(&self, _path: &Path) -> AppResult<()> {
        Ok(())
    }

    fn owns(&self, _path: &Path) -> bool {
        false
    }

    fn is_saved_article(&self, _path: &Path) -> bool {
        false
    }

    async fn saved_article(&self, _path: &Path) -> Option<SavedArticle> {
        None
    }
}
