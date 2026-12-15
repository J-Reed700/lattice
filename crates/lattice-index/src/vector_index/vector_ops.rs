/// True when the two vectors can be compared at all. A runtime check, not
/// `debug_assert_eq!`: the SIMD paths read `b` at offsets derived from
/// `a.len()`, so a mismatch would be an out-of-bounds read in release, and
/// vectors from different models really can meet.
#[inline]
fn dimensions_match(a: &[f32], b: &[f32]) -> bool {
    if a.len() == b.len() {
        return true;
    }

    #[cfg(debug_assertions)]
    {
        // global-state: says this once per process, as the log is process-wide.
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::warn!(
                a_len = a.len(),
                b_len = b.len(),
                "cosine similarity called with mismatched dimensions; returning 0.0. \
                 This usually means the embeddings table holds vectors from more than one model."
            );
        }
    }

    false
}

#[inline]
pub fn cosine_similarity_naive(a: &[f32], b: &[f32]) -> f32 {
    if !dimensions_match(a, b) {
        return 0.0;
    }

    let mut dot = 0.0f32;
    let mut a_norm = 0.0f32;
    let mut b_norm = 0.0f32;

    for (&a_val, &b_val) in a.iter().zip(b.iter()) {
        dot += a_val * b_val;
        a_norm += a_val * a_val;
        b_norm += b_val * b_val;
    }

    let denominator = a_norm.sqrt() * b_norm.sqrt();
    if denominator == 0.0 || !denominator.is_finite() {
        return 0.0; // Two zero vectors have 0 similarity
    }
    dot / denominator
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(unsafe_code)]
#[inline]
// SAFETY: Caller has confirmed AVX2+FMA via runtime CPU detection and verified
// `a.len() == b.len()`. `_mm256_loadu_ps` accepts arbitrary byte alignment.
unsafe fn cosine_similarity_avx2_impl(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;

    let len = a.len();
    let mut dot_sum = _mm256_setzero_ps();
    let mut a_norm_sum = _mm256_setzero_ps();
    let mut b_norm_sum = _mm256_setzero_ps();

    let chunks = len / 8;
    let remainder = len % 8;

    for i in 0..chunks {
        let offset = i * 8;
        // SAFETY: Pointer arithmetic and SIMD loads are safe here because:
        // 1. offset = i * 8 where i < chunks, and chunks = len / 8
        // 2. Therefore offset + 8 <= len, so all accesses are in bounds
        // 3. _mm256_loadu_ps accepts unaligned pointers, no alignment requirement
        // 4. The slices are valid for the duration of this call (borrowed from caller)
        // 5. f32 data is always valid for SIMD operations (NaN/infinity are ok)
        let va = _mm256_loadu_ps(a.as_ptr().add(offset));
        let vb = _mm256_loadu_ps(b.as_ptr().add(offset));

        dot_sum = _mm256_fmadd_ps(va, vb, dot_sum);
        a_norm_sum = _mm256_fmadd_ps(va, va, a_norm_sum);
        b_norm_sum = _mm256_fmadd_ps(vb, vb, b_norm_sum);
    }

    let mut dot = hsum_ps_avx(dot_sum);
    let mut a_norm = hsum_ps_avx(a_norm_sum);
    let mut b_norm = hsum_ps_avx(b_norm_sum);

    if remainder > 0 {
        let offset = chunks * 8;
        for (&a_value, &b_value) in a
            .iter()
            .skip(offset)
            .zip(b.iter().skip(offset))
            .take(remainder)
        {
            dot += a_value * b_value;
            a_norm += a_value * a_value;
            b_norm += b_value * b_value;
        }
    }

    let denominator = a_norm.sqrt() * b_norm.sqrt();
    if denominator == 0.0 || !denominator.is_finite() {
        return 0.0; // Two zero vectors have 0 similarity
    }
    dot / denominator
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(unsafe_code)]
#[inline]
unsafe fn hsum_ps_avx(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;

    let hi = _mm256_extractf128_ps(v, 1);
    let lo = _mm256_castps256_ps128(v);
    let sum128 = _mm_add_ps(hi, lo);

    let shuf = _mm_movehdup_ps(sum128);
    let sums = _mm_add_ps(sum128, shuf);
    let shuf = _mm_movehl_ps(shuf, sums);
    let sums = _mm_add_ss(sums, shuf);

    _mm_cvtss_f32(sums)
}

/// SIMD-accelerated cosine similarity using runtime AVX2+FMA feature detection
/// with scalar fallback.
#[cfg(target_arch = "x86_64")]
pub fn cosine_similarity_simd(a: &[f32], b: &[f32]) -> f32 {
    // Hard gate before any SIMD path: the unsafe implementations below index
    // `b` using offsets derived from `a.len()`.
    if !dimensions_match(a, b) {
        return 0.0;
    }

    if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // Log once on first use (in debug builds)
        #[cfg(debug_assertions)]
        {
            // global-state: says this once per process, as the log is process-wide.
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::debug!("Using AVX2+FMA SIMD acceleration for cosine similarity");
            }
        }

        // SAFETY: Runtime feature detection confirmed AVX2+FMA, and
        // `dimensions_match` confirmed `a.len() == b.len()`.
        #[allow(unsafe_code)]
        unsafe {
            cosine_similarity_avx2_impl(a, b)
        }
    } else {
        // Log fallback reason (in debug builds)
        #[cfg(debug_assertions)]
        {
            // global-state: says this once per process, as the log is process-wide.
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let has_avx2 = is_x86_feature_detected!("avx2");
                let has_fma = is_x86_feature_detected!("fma");
                tracing::debug!(
                    "Falling back to naive cosine similarity (AVX2: {}, FMA: {})",
                    has_avx2,
                    has_fma
                );
            }
        }
        cosine_similarity_naive(a, b)
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(unsafe_code)]
#[inline]
// SAFETY: Caller verified `a.len() == b.len()` and NEON support. AArch64
// `vld1q_f32` (`LD1`) requires only 4-byte (`f32`) element alignment, which
// `&[f32]` always guarantees — no 16-byte alignment check is needed.
unsafe fn cosine_similarity_neon_impl(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::aarch64::*;

    let len = a.len();
    let mut dot_sum = vdupq_n_f32(0.0);
    let mut a_norm_sum = vdupq_n_f32(0.0);
    let mut b_norm_sum = vdupq_n_f32(0.0);

    let chunks = len / 4;
    let remainder = len % 4;

    for i in 0..chunks {
        let offset = i * 4;
        // SAFETY: `offset + 4 <= len == a.len() == b.len()`, and `&[f32]`
        // guarantees 4-byte alignment required by AArch64 `vld1q_f32`.
        let va = vld1q_f32(a.as_ptr().add(offset));
        let vb = vld1q_f32(b.as_ptr().add(offset));

        dot_sum = vfmaq_f32(dot_sum, va, vb);
        a_norm_sum = vfmaq_f32(a_norm_sum, va, va);
        b_norm_sum = vfmaq_f32(b_norm_sum, vb, vb);
    }

    let mut dot = vaddvq_f32(dot_sum);
    let mut a_norm = vaddvq_f32(a_norm_sum);
    let mut b_norm = vaddvq_f32(b_norm_sum);

    if remainder > 0 {
        let offset = chunks * 4;
        for (&a_val, &b_val) in a
            .iter()
            .skip(offset)
            .zip(b.iter().skip(offset))
            .take(remainder)
        {
            dot += a_val * b_val;
            a_norm += a_val * a_val;
            b_norm += b_val * b_val;
        }
    }

    let denominator = a_norm.sqrt() * b_norm.sqrt();
    if denominator == 0.0 || !denominator.is_finite() {
        return 0.0; // Two zero vectors have 0 similarity
    }
    dot / denominator
}

/// SIMD-accelerated cosine similarity using AArch64 NEON intrinsics with
/// scalar fallback.
#[cfg(target_arch = "aarch64")]
pub fn cosine_similarity_simd(a: &[f32], b: &[f32]) -> f32 {
    // Hard gate before any SIMD path: the unsafe implementations below index
    // `b` using offsets derived from `a.len()`.
    if !dimensions_match(a, b) {
        return 0.0;
    }

    if std::arch::is_aarch64_feature_detected!("neon") {
        // Log once on first use (in debug builds)
        #[cfg(debug_assertions)]
        {
            // global-state: says this once per process, as the log is process-wide.
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::debug!("Using ARM NEON SIMD acceleration for cosine similarity");
            }
        }

        // SAFETY: NEON support and `a.len() == b.len()` were checked above, and
        // Rust `&[f32]` slices satisfy AArch64 `vld1q_f32`'s 4-byte alignment.
        #[allow(unsafe_code)]
        unsafe {
            cosine_similarity_neon_impl(a, b)
        }
    } else {
        #[cfg(debug_assertions)]
        {
            // global-state: says this once per process, as the log is process-wide.
            static LOGGED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(
                    "NEON not detected on aarch64, falling back to naive implementation"
                );
            }
        }
        cosine_similarity_naive(a, b)
    }
}

/// Fallback implementation for architectures without SIMD support
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub fn cosine_similarity_simd(a: &[f32], b: &[f32]) -> f32 {
    // Log architecture info (in debug builds)
    #[cfg(debug_assertions)]
    {
        // global-state: says this once per process, as the log is process-wide.
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::debug!("No SIMD support for current architecture, using naive implementation");
        }
    }
    cosine_similarity_naive(a, b)
}

/// PERFORMANCE: Parallel batch cosine similarity computation using rayon for multi-core acceleration
pub fn cosine_similarity_batch_simd(query: &[f32], embeddings: &[Vec<f32>]) -> Vec<f32> {
    use rayon::prelude::*;

    embeddings
        .par_iter()
        .map(|emb| cosine_similarity_simd(query, emb))
        .collect()
}

#[inline]
pub fn normalize_vector(vec: &mut [f32]) {
    let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in vec.iter_mut() {
            *x /= norm;
        }
    }
}

pub fn normalize_batch(embeddings: &mut [Vec<f32>]) {
    for emb in embeddings.iter_mut() {
        normalize_vector(emb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mismatched dimensions must degrade to 0.0 rather than read out of
    /// bounds. Run this in release too (`cargo test --release`): in debug the
    /// old `debug_assert_eq!` would have panicked, which masked the fact that
    /// release performed an OOB SIMD read instead.
    #[test]
    fn mismatched_dimensions_return_zero_not_undefined_behaviour() {
        // Long enough that the SIMD path takes several 8-wide chunks, so a
        // missing tail in `b` would definitely be read past the end.
        let a: Vec<f32> = (0..768).map(|i| i as f32 * 0.01).collect();
        let b: Vec<f32> = (0..384).map(|i| i as f32 * 0.01).collect();

        assert_eq!(cosine_similarity_simd(&a, &b), 0.0);
        assert_eq!(cosine_similarity_simd(&b, &a), 0.0);
        assert_eq!(cosine_similarity_naive(&a, &b), 0.0);
        assert_eq!(cosine_similarity_naive(&b, &a), 0.0);
    }

    /// Off-by-one lengths are the nastiest case: the chunk loop completes and
    /// only the scalar remainder walks off the end.
    #[test]
    fn off_by_one_dimensions_return_zero() {
        let a: Vec<f32> = vec![1.0; 385];
        let b: Vec<f32> = vec![1.0; 384];
        assert_eq!(cosine_similarity_simd(&a, &b), 0.0);
        assert_eq!(cosine_similarity_simd(&b, &a), 0.0);
    }

    #[test]
    fn empty_against_non_empty_returns_zero() {
        let a: Vec<f32> = Vec::new();
        let b: Vec<f32> = vec![1.0; 384];
        assert_eq!(cosine_similarity_simd(&a, &b), 0.0);
        assert_eq!(cosine_similarity_simd(&b, &a), 0.0);
    }

    /// The guard must not change results for well-formed input.
    #[test]
    fn matching_dimensions_are_unaffected_by_the_guard() {
        let a: Vec<f32> = (0..384).map(|i| (i as f32).sin()).collect();
        let b: Vec<f32> = (0..384).map(|i| (i as f32).cos()).collect();

        let simd = cosine_similarity_simd(&a, &b);
        let naive = cosine_similarity_naive(&a, &b);
        assert!(
            (simd - naive).abs() < 1e-4,
            "simd {} and naive {} should agree",
            simd,
            naive
        );
        assert!((cosine_similarity_simd(&a, &a) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn test_cosine_similarity_naive() {
        let a = vec![1.0, 2.0, 3.0];
        let b = vec![4.0, 5.0, 6.0];
        let sim = cosine_similarity_naive(&a, &b);
        assert!((sim - 0.9746318).abs() < 1e-5);
    }

    #[test]
    fn test_cosine_similarity_simd() {
        let a: Vec<f32> = (0..384).map(|i| i as f32).collect();
        let b: Vec<f32> = (0..384).map(|i| (i * 2) as f32).collect();

        let sim_naive = cosine_similarity_naive(&a, &b);
        let sim_simd = cosine_similarity_simd(&a, &b);

        assert!((sim_naive - sim_simd).abs() < 1e-4);
    }

    #[test]
    fn test_normalize() {
        let mut vec = vec![3.0, 4.0];
        normalize_vector(&mut vec);

        let norm: f32 = vec.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
    }

    #[test]
    fn test_cpu_feature_detection() {
        // This test verifies that the SIMD path is taken when features are available
        let a = vec![1.0, 2.0, 3.0, 4.0];
        let b = vec![5.0, 6.0, 7.0, 8.0];

        let result = cosine_similarity_simd(&a, &b);
        assert!(result.is_finite());
        assert!((-1.0..=1.0).contains(&result));
    }

    #[test]
    fn test_simd_handles_subslice_4_byte_alignment() {
        // Subslices offset by 1..4 f32 elements exercise 4/8/12-byte pointer
        // alignments on AArch64 NEON and x86_64 AVX2 without falling back.
        let a: Vec<f32> = (0..389).map(|i| ((i as f32) * 0.13).sin()).collect();
        let b: Vec<f32> = (0..389).map(|i| ((i as f32) * 0.29).cos()).collect();
        for offset in 0..4 {
            let sa = &a[offset..offset + 385];
            let sb = &b[offset..offset + 385];
            let simd = cosine_similarity_simd(sa, sb);
            let naive = cosine_similarity_naive(sa, sb);
            assert!(
                (simd - naive).abs() < 1e-5,
                "offset={offset} simd={simd} naive={naive}"
            );
        }
    }

    // Tests for division-by-zero edge cases
    #[test]
    fn test_cosine_similarity_zero_vectors() {
        let a = vec![0.0; 384];
        let b = vec![0.0; 384];
        let result = cosine_similarity_naive(&a, &b);
        assert!(result.is_finite(), "Should not return NaN");
        assert_eq!(result, 0.0, "Zero vectors should have 0 similarity");
    }

    #[test]
    fn test_cosine_similarity_one_zero_vector() {
        let a = vec![1.0; 384];
        let b = vec![0.0; 384];
        let result = cosine_similarity_naive(&a, &b);
        assert!(result.is_finite(), "Should not return NaN");
        assert_eq!(result, 0.0, "One zero vector should have 0 similarity");
    }

    #[test]
    fn test_cosine_similarity_identical_vectors() {
        let a = vec![1.0; 384];
        let b = vec![1.0; 384];
        let result = cosine_similarity_naive(&a, &b);
        assert!(result.is_finite(), "Should not return NaN");
        assert!(
            (result - 1.0).abs() < 1e-6,
            "Identical vectors should have similarity ~1.0"
        );
    }

    #[test]
    fn test_cosine_similarity_orthogonal() {
        let mut a = vec![0.0; 384];
        let mut b = vec![0.0; 384];
        a[0] = 1.0;
        b[1] = 1.0;
        let result = cosine_similarity_naive(&a, &b);
        assert!(result.is_finite(), "Should not return NaN");
        assert!(
            result.abs() < 1e-6,
            "Orthogonal vectors should have similarity ~0.0"
        );
    }

    #[test]
    fn test_cosine_similarity_simd_zero_vectors() {
        let a = vec![0.0; 384];
        let b = vec![0.0; 384];
        let result = cosine_similarity_simd(&a, &b);
        assert!(
            result.is_finite(),
            "SIMD should not return NaN for zero vectors"
        );
        assert_eq!(result, 0.0, "SIMD zero vectors should have 0 similarity");
    }

    #[test]
    fn test_cosine_similarity_simd_one_zero() {
        let a = vec![1.0; 384];
        let b = vec![0.0; 384];
        let result = cosine_similarity_simd(&a, &b);
        assert!(result.is_finite(), "SIMD should not return NaN");
        assert_eq!(result, 0.0, "SIMD one zero vector should have 0 similarity");
    }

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

    #[test]
    fn test_normalize_zero_vector() {
        let mut vec = vec![0.0; 10];
        normalize_vector(&mut vec);

        for &val in &vec {
            assert!(val.is_finite());
            assert_eq!(val, 0.0);
        }
    }
}
