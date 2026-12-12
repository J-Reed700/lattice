//! Review's backend, end to end over a real (migrated) database, with the git
//! ports served from memory (`support`): what a comparison resolves to, what a
//! round holds, how a refresh moves discussions in one transaction, what a
//! filter shows and hides, what the repository module writes, how discussions
//! are written and counted, what two rounds differ by, what a watch
//! announces, and what a chat bound to a review is told, can ask and hands on.

mod diffs;
mod discussions;
mod files;
mod handoff;
mod interdiff;
mod presets;
mod prompt;
mod refresh;
mod repository;
mod reviews;
mod support;
mod tools;
mod turn;
mod watcher;
