//! End-to-end evaluations driving Lattice's real shipped Rust harnesses
//! (Explorer, Web Sourcing, and Study Flashcards) both deterministically in CI
//! and against a live `llama.cpp` server (`#[ignore]`).

pub mod explorer;
pub mod sourcing;
pub mod study;
