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

#[cfg(test)]
mod diffs;
#[cfg(test)]
mod discussions;
#[cfg(test)]
mod files;
#[cfg(test)]
mod forge;
#[cfg(test)]
mod forge_publish;
#[cfg(test)]
mod forge_support;
#[cfg(test)]
mod handoff;
#[cfg(test)]
mod interdiff;
#[cfg(test)]
mod kept;
#[cfg(test)]
mod non_git;
#[cfg(test)]
mod non_git_hardening;
mod pass;
pub mod pass_eval;
#[cfg(test)]
mod pass_steps;
#[cfg(test)]
mod presets;
#[cfg(test)]
mod prompt;
#[cfg(test)]
mod refresh;
#[cfg(test)]
mod repository;
#[cfg(test)]
mod reviews;
mod support;
#[cfg(test)]
mod tools;
#[cfg(test)]
mod turn;
#[cfg(test)]
mod watcher;
