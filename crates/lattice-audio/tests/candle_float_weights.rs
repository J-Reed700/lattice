//! Verifies the x86 non-AVX2 float-weight recommendation without mutating
//! process-wide environment variables at runtime.
#![cfg(all(target_arch = "x86_64", not(target_feature = "avx2")))]

#[test]
fn recommended_candle_env_requests_dequantized_weights_on_x86_without_avx2() {
    let vars = lattice_audio::transcription::engine::recommended_candle_env();
    assert!(vars.contains(&("CANDLE_DEQUANTIZE_ALL", "1")));
}
