// `file_cleanup` lives here; the other two are re-exported from the crates that
// own them.
pub mod file_cleanup;
pub use lattice_core::shared::memory_admission;
pub use lattice_indexing::metadata_extraction;
