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
//! - `interdiff` — a file between two rounds, whatever the heads are
//! - `kept` — the text of versions of files git does not keep (the staged
//!   files, the files on disk), written with each round, so a discussion
//!   follows the code across edits and an earlier round can be compared
//! - `pass` — the background pass of "Review with AI" for a change too large
//!   for one turn: the `git_review.pass` job, its plan, its model calls and the
//!   drafts it writes
//! - `forge` — reviews of pull and merge requests: the code hosts and their
//!   tokens, opening a change request, reading its files through the host
//!   when the repository lacks them, importing its threads, its overview and
//!   conversation; and publishing, in its own files (`forge::publish`)
//! - `watcher` — while a window has a review open, noticing that its
//!   repository moved on
//! - `events` — the port that tells the page (`git-review://changed`)
//! - `binding` — making a conversation a chat about a review
//! - `turn` — the chat's source for a conversation bound to a review: the
//!   review block (`prompt`), the model's tools (`tools`) and the names it
//!   points at lines by (`references`)
//! - `handoff` — the comments as a message for an agent, as Markdown, and the
//!   message "Review with AI" sends
//! - `fingerprint` — what a round resolved to, in the string it stores
//! - `diff_cache` — recent diffs, bounded to 64 MiB
//! - `globs` — `.gitignore`-style patterns compiled for the domain's rules
//! - `repository` — the only SQL of a review itself: reviews, rounds, files,
//!   discussions, marks, presets and per-repository settings
//! - `binding_repository` — the SQL of a chat's binding to a review and of the
//!   small reads a turn needs beside the review's own tables
//! - `di` — the service's wiring and its accessor on the container
//! - `plugin::init()` — the `git-review` Tauri plugin

mod binding;
mod binding_repository;
pub mod di;
mod diff_cache;
mod diffs;
mod discussions;
mod errors;
pub mod events;
mod filters;
mod fingerprint;
mod forge;
mod globs;
mod handoff;
mod interdiff;
mod kept;
mod lens_prompts;
mod notes;
pub mod pass;
pub mod plugin;
mod prompt;
mod reanchor;
mod references;
mod repository;
pub mod service;
mod session;
mod snapshots;
mod sources;
mod tools;
pub mod turn;
mod unified;
mod watcher;

#[cfg(test)]
mod tests;
