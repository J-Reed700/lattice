//! Review's backend, end to end over a real (migrated) database, with the git
//! ports served from memory (`support`): what a comparison resolves to, what a
//! round holds, how a refresh moves discussions in one transaction, what a
//! filter shows and hides, and what the repository module writes.

mod diffs;
mod files;
mod presets;
mod refresh;
mod repository;
mod reviews;
mod support;
