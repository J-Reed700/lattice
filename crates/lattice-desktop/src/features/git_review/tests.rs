//! Review's backend, end to end over a real (migrated) database, with the git
//! ports served from memory (`support`): what a comparison resolves to, what a
//! round holds, how a refresh moves discussions in one transaction, what a
//! filter shows and hides, what the repository module writes, how discussions
//! are written and counted, what two rounds differ by, what a round keeps of
//! the files git does not hold, what a watch announces, what a chat bound to a
//! review is told, can ask and hands on, and what the background pass of
//! "Review with AI" reads, writes and survives, and, with a code host in
//! memory (`forge_support`), how a pull or merge request is opened, read,
//! synced and refreshed (`forge`) and what is published to its host
//! (`forge_publish`).

mod diffs;
mod discussions;
mod files;
mod forge;
mod forge_publish;
mod forge_support;
mod handoff;
mod interdiff;
mod kept;
mod non_git;
mod non_git_hardening;
mod pass;
mod pass_eval;
mod pass_steps;
mod presets;
mod prompt;
mod refresh;
mod repository;
mod reviews;
mod support;
mod tools;
mod turn;
mod watcher;
