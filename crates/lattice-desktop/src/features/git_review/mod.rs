//! # Review (`git_review`) feature
//!
//! A set of git changes read the way a wide screen allows, one column per
//! changed file (docs/design/2026-12-11-review.md). A review is a saved
//! comparison of one repository. Each time it is resolved it makes a round (a
//! snapshot): the comparison pinned to object ids, with the list of files it
//! showed. The latest round is the one shown, and it never changes by
//! itself; when the repository moves on the review says so, and a refresh
//! makes the next round and moves every discussion's anchor along with it, in
//! one transaction.
//!
//! This feature reads a repository only through core's ports
//! (`GitOpenerPort`, `GitRepositoryPort`, `TextDiffPort`), whose adapters the
//! composition root builds, and it never writes to the repository. It names no
//! other feature: the conversations of a review are reached through the
//! `ReviewThreads` port, bound where both are visible.
//!
//! ## Public surface
//!
//! - `service::GitReviewService` — what the commands ask: repositories, refs
//!   and commits, reviews, rounds, files, diffs, presets and settings
//! - `session::ReviewSession` — one opened repository: resolves a comparison
//!   to the two sides it reads, builds a round's files, serves diffs
//! - `snapshots` — making a round and refreshing it, and staleness
//! - `reanchor` — moving discussions' anchors to a new round
//! - `filters` — a round's files through a filter, presets, repository settings
//! - `diffs` — a file's diff, a file at another commit, "viewed" marks
//! - `discussions` — starting, replying to, editing and resolving discussions,
//!   and the assistant's drafts
//! - `interdiff` — a file between two rounds
//! - `watcher` — while a window has a review open, noticing that its
//!   repository moved on
//! - `events` — the port that tells the page (`git-review://changed`)
//! - `fingerprint` — what a round resolved to, in the string it stores
//! - `diff_cache` — recent diffs, bounded to 64 MiB
//! - `globs` — `.gitignore`-style patterns compiled for the domain's rules
//! - `repository` — the only SQL: reviews, rounds, files, discussions, marks,
//!   presets and per-repository settings
//! - `di` — the service's wiring and its accessor on the container
//! - `plugin::init()` — the `git-review` Tauri plugin

pub mod di;
mod diff_cache;
mod diffs;
mod discussions;
mod errors;
pub mod events;
mod filters;
mod fingerprint;
mod globs;
mod interdiff;
pub mod plugin;
mod reanchor;
mod repository;
pub mod service;
mod session;
mod snapshots;
mod watcher;

#[cfg(test)]
mod tests;
