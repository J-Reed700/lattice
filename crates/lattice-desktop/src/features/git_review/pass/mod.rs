//! The background pass of "Review with AI" (design §10.9).
//!
//! A change that fits one chat turn is reviewed in the chat. One that does not
//! is read by the durable job `git_review.pass`: one model call for each file
//! or small group of files, admitted by the model's scheduler like any other
//! background work, each answer read, checked and written as drafts exactly as
//! `propose_comment` would write them, so every draft shows in the columns as
//! it is written. An optional second call judges each draft against the lines
//! it points at, and only the drafts it keeps are written.
//!
//! - `plan` — what fits one turn, which files a pass covers, how a file's
//!   changes are cut into pieces and grouped into calls
//! - `prompt`, `reply` — what the model is asked, and reading what it answers
//! - `draft` — a comment through the checks, and written as a draft
//! - `run` — one pass, a call at a time (`PassRun`): the job drives it, and so
//!   do the tests and the eval
//! - `summary` — what a pass did, and the message it ends with
//! - `job` — the job kind, its handler, and how it resumes after a restart
//! - `start` — asking for a pass, and cancelling it
//! - `activity` — the pass in the activity view
//!
//! The limits, all in `plan`: a pass reads at most `PASS_MAX_FILES` files and
//! makes at most `PASS_MAX_CALLS` model calls, and says when it hit either.

mod activity;
mod draft;
pub mod job;
pub mod plan;
pub(in crate::features::git_review) mod prompt;
mod reply;
pub mod run;
mod start;
pub mod summary;

pub use job::{PassRequest, KIND};

use futures::future::BoxFuture;
use lattice_core::application::ports::llm_port::PinnedModel;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_core::shared::Result;
use std::sync::{Arc, OnceLock};

/// The model a pass reads with: the one the review's chat runs on, pinned for
/// the whole pass. Takes the chat's conversation id. The composition root
/// provides it, since this feature names no chat.
pub type PassModelLoader =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<PinnedModel>> + Send + Sync>;

/// Where the service keeps the job runtime passes are queued on, once the app
/// has handed it over. Only the running app has one.
#[derive(Default)]
pub struct PassSlot {
    jobs: OnceLock<Arc<JobRuntime>>,
}

impl PassSlot {
    pub(super) fn jobs(&self) -> Option<&Arc<JobRuntime>> {
        self.jobs.get()
    }

    pub(super) fn set(&self, jobs: Arc<JobRuntime>) {
        // Handed over once, at startup; a second hand-over changes nothing.
        let _ = self.jobs.set(jobs);
    }
}
