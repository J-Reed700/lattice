//! Verifies the recommended Candle thread configuration without mutating
//! process-wide environment variables at runtime.

#[test]
fn recommended_candle_env_specifies_inference_thread_limit() {
    let vars = lattice_audio::transcription::engine::recommended_candle_env();
    assert!(vars.contains(&("CANDLE_NUM_THREADS", "4")));
}
