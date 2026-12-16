//! Vector math operations for `lattice-index`.
//!
//! Scalar and SIMD single-vector cosine similarity and normalization live in
//! [`lattice_core::shared::vector_ops`] so other crates (e.g. conversation
//! recall) do not need to depend on `lattice-index` for shared math.

pub use lattice_core::shared::vector_ops::{
    cosine_similarity_naive, cosine_similarity_simd, normalize_batch, normalize_vector,
};

/// PERFORMANCE: Parallel batch cosine similarity computation using rayon for multi-core acceleration
pub fn cosine_similarity_batch_simd(query: &[f32], embeddings: &[Vec<f32>]) -> Vec<f32> {
    use rayon::prelude::*;

    embeddings
        .par_iter()
        .map(|emb| cosine_similarity_simd(query, emb))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cosine_similarity_batch_with_zeros() {
        let query = vec![0.0; 384];
        let embeddings = vec![vec![0.0; 384], vec![1.0; 384], vec![0.0; 384]];

        let results = cosine_similarity_batch_simd(&query, &embeddings);

        assert_eq!(results.len(), 3);
        for result in results {
            assert!(result.is_finite(), "Batch should not return NaN");
            assert_eq!(result, 0.0, "All should be 0 with zero query");
        }
    }
}
