// Production code denies these lints in the workspace manifest. Tests may use
// panics and unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![deny(unsafe_code)]

//! # Lattice Audio
//!
//! On-device speech synthesis (Kokoro-82M TTS + G2P) and speech recognition
//! (Whisper STT + Symphonia/Rubato audio decoding) on Candle.
//!
//! Isolates heavy ML/audio dependencies (`candle-*`, `symphonia`, `rubato`)
//! from `lattice-desktop` so ordinary desktop edits never relink them.

pub mod compute_device;
pub mod speech;
pub mod transcription;
