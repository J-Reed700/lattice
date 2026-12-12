//! Review's backend, end to end over a real (migrated) database, with the git
//! ports served from memory (`support`): what a comparison resolves to, what a
//! round holds, how a refresh moves discussions in one transaction, what a
//! filter shows and hides, what the repository module writes, how discussions
//! are written and counted, what two rounds differ by, what a round keeps of
//! the files git does not hold, what a watch announces, what a chat bound to a
//! review is told, can ask and hands on, and what the background pass of
//! "Review with AI" reads, writes and survives.

mod diffs;
mod discussions;
mod files;
mod handoff;
mod interdiff;
mod kept;
mod pass;
mod pass_eval;
mod presets;
mod prompt;
mod refresh;
mod repository;
mod reviews;
mod support;
mod tools;
mod turn;
mod watcher;
