//! One pass over a round's files: read each file's changes, ask the model what
//! the author should look at, check what it said, and write what passes as
//! drafts (design §10.9).
//!
//! The pass moves a call at a time, so a job can save its place between calls
//! and a test or an eval can drive it without a job runtime. A call reads a
//! file's changes, or several small files' together; a file too large for one
//! call is read in pieces. Each piece of a file is read in whole blocks of
//! changes, so what the model sees is what a reader of the column sees.
//!
//! Everything the model says is untrusted until it has passed the checks of
//! `propose_comment` (`draft`), and, when the second look is on, until the
//! model has been asked a second time whether each draft is true of the lines
//! it points at. A draft that fails either is not written.

use super::draft::{self, Prepared};
use super::plan::{self, Grouper, Piece, PASS_MAX_CALLS};
use super::prompt;
use super::reply::{self, Finding, Unreadable};
use super::summary::{PassSummary, Stop};
use crate::features::git_review::errors::snapshot_not_found;
use crate::features::git_review::lens_prompts;
use crate::features::git_review::repository;
use crate::features::git_review::service::GitReviewService;
use crate::features::git_review::unified;
use lattice_core::application::contracts::git_review::FileChangeDto;
use lattice_core::application::ports::llm_port::InferencePriority;
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::completion_input::{complete_text, TextCall};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    classify_paths, ChangeKind, DiffOptions, RepoPath, ReviewId, ReviewLens, Side, SnapshotId,
};
use lattice_core::shared::{AppError, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// What a pass is asked to do.
#[derive(Debug, Clone)]
pub struct PassParams {
    pub review: ReviewId,
    /// The round whose files are read: the review's latest when the pass starts.
    pub snapshot: SnapshotId,
    /// The chat the drafts are written for.
    pub conversation_id: String,
    /// The files to read, in order.
    pub paths: Vec<String>,
    /// Whether a second call checks each draft before it is written.
    pub verify: bool,
    /// Optional explicit lens override; when `None`, uses the review's stored lens.
    pub lens: Option<ReviewLens>,
}

/// What one step of the pass finished.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UnitOutcome {
    /// Files that are done: read, or found to have nothing to read.
    pub finished: Vec<String>,
    /// What the step did.
    pub delta: PassSummary,
}

/// The two versions of a file, as the model was shown them.
struct Versions {
    base: Option<String>,
    head: Option<String>,
}

impl Versions {
    fn side(&self, side: Side) -> Option<&str> {
        match side {
            Side::Base => self.base.as_deref(),
            Side::Head => self.head.as_deref(),
        }
    }
}

pub struct PassRun {
    service: Arc<GitReviewService>,
    llm: Arc<dyn LLMPort>,
    review: ReviewId,
    snapshot: SnapshotId,
    title: String,
    round: u32,
    conversation_id: String,
    verify: bool,
    review_system: String,
    verify_system: String,
    cancel: CancellationToken,
    files: HashMap<String, FileChangeDto>,
    queue: VecDeque<String>,
    budget: usize,
    grouper: Grouper,
    ready: VecDeque<Vec<Piece>>,
    /// The versions of the files being read, until each is finished: the
    /// checks of what the model said about it are made against them.
    versions: HashMap<String, Arc<Versions>>,
    /// Files with a piece nobody could read the answer for, so far.
    unanswered: HashSet<String>,
    /// Files finished since the last step reported: those with nothing to read.
    finished: Vec<String>,
    /// What was counted since the last step reported, for those files.
    pending: PassSummary,
    /// Everything the pass has done, what it did before it was resumed included.
    summary: PassSummary,
    stop: Option<Stop>,
}

impl PassRun {
    /// Opens the round to read. `resumed` is what an earlier attempt of the
    /// same pass already did, so the limits hold across a restart.
    pub async fn open(
        service: Arc<GitReviewService>,
        llm: Arc<dyn LLMPort>,
        params: PassParams,
        cancel: CancellationToken,
        resumed: PassSummary,
    ) -> Result<Self> {
        let context =
            repository::snapshot_context(&service.database, &params.review, &params.snapshot)
                .await?
                .ok_or_else(snapshot_not_found)?;
        let listing = service
            .files(&params.review, &params.snapshot, &Filter::default())
            .await?;
        let content_kind = classify_paths(listing.files.iter().map(|file| file.path.as_str()));
        let lens = params.lens.unwrap_or(context.review.lens);
        let is_git = context.review.comparison.is_git();
        let single_doc = context.review.comparison.is_single_document();
        let window_tokens = llm.max_context_tokens();
        let chars_per_token = llm.chars_per_token();
        let budget = plan::unit_chars(window_tokens, chars_per_token);
        let system_budget = plan::system_budget_chars(window_tokens, chars_per_token);
        let review_system = lens_prompts::pass_review_system(
            &lens,
            content_kind,
            is_git,
            single_doc,
            system_budget,
        );
        let verify_system = lens_prompts::pass_verify_system(
            &lens,
            content_kind,
            is_git,
            single_doc,
            system_budget,
        );
        let files = listing
            .files
            .into_iter()
            .map(|file| (file.path.clone(), file))
            .collect();
        Ok(Self {
            service,
            llm,
            review: params.review,
            snapshot: params.snapshot,
            title: context.review.title,
            round: context.snapshot.sequence,
            conversation_id: params.conversation_id,
            verify: params.verify,
            review_system,
            verify_system,
            cancel,
            files,
            queue: params.paths.into(),
            budget,
            grouper: Grouper::new(budget),
            ready: VecDeque::new(),
            versions: HashMap::new(),
            unanswered: HashSet::new(),
            finished: Vec::new(),
            pending: PassSummary::default(),
            summary: resumed,
            stop: None,
        })
    }

    /// Everything the pass has done.
    pub fn summary(&self) -> &PassSummary {
        &self.summary
    }

    /// Why the pass ended before every file was read, if it did.
    pub fn stop(&self) -> Option<Stop> {
        self.stop
    }

    /// How many files' versions the run still holds.
    #[cfg(test)]
    pub fn held(&self) -> usize {
        self.versions.len()
    }

    /// What was finished after the last step: the last files may have had
    /// nothing to read, and so no step of their own.
    pub fn rest(&mut self) -> UnitOutcome {
        let delta = std::mem::take(&mut self.pending);
        self.summary.absorb(&delta);
        UnitOutcome {
            finished: std::mem::take(&mut self.finished),
            delta,
        }
    }

    /// Runs the pass to its end, counting what its last files left (those with
    /// nothing to read, which no call followed).
    pub async fn run_to_end(&mut self) -> Result<()> {
        while self.next_unit().await?.is_some() {}
        self.rest();
        Ok(())
    }

    /// Reads and answers for the next call's worth of files. `None` when there
    /// is nothing left to read, or the pass has stopped. `Cancelled` once the
    /// pass's token is: a call waiting on the model ends then, and what the
    /// model has answered is written whole before the step returns.
    pub async fn next_unit(&mut self) -> Result<Option<UnitOutcome>> {
        loop {
            if self.stop.is_some() {
                return Ok(None);
            }
            if self.cancel.is_cancelled() {
                return Err(stopped());
            }
            if let Some(unit) = self.ready.pop_front() {
                return self.run_unit(unit).await.map(Some);
            }
            if let Some(path) = self.queue.pop_front() {
                self.read_file(&path).await;
                continue;
            }
            match self.grouper.finish() {
                Some(unit) => self.ready.push_back(unit),
                None => return Ok(None),
            }
        }
    }

    /// Reads a file's changes into pieces for the next calls. A file that
    /// cannot be read is counted, and is finished: reading it again would say
    /// the same.
    async fn read_file(&mut self, path: &str) {
        let Some(file) = self.files.get(path).cloned() else {
            return self.unreadable(path, "it is not one of this round's files");
        };
        let diff = match RepoPath::parse(path) {
            Ok(repo_path) => {
                self.service
                    .file_diff(
                        &self.review,
                        &self.snapshot,
                        &repo_path,
                        DiffOptions::default(),
                        false,
                    )
                    .await
            }
            Err(error) => Err(error.into()),
        };
        let diff = match diff {
            Ok(diff) => diff,
            Err(error) => return self.unreadable(path, &error.to_string()),
        };
        if [&diff.base, &diff.head]
            .into_iter()
            .flatten()
            .any(|side| side.binary || side.text.is_none())
        {
            return self.unreadable(path, "it has no text to read");
        }
        let versions = Versions {
            base: diff.base.as_ref().and_then(|side| side.text.clone()),
            head: diff.head.as_ref().and_then(|side| side.text.clone()),
        };
        let hunks = unified::hunks(
            versions.base.as_deref().unwrap_or_default(),
            versions.head.as_deref().unwrap_or_default(),
            &diff.diff.changes,
        );
        if hunks.is_empty() {
            // Nothing changed under the diff's options (only whitespace did).
            self.finished.push(path.to_owned());
            return;
        }
        let blocks: Vec<String> = hunks.iter().map(unified::Hunk::text).collect();
        let chunks = plan::chunks(&blocks, self.budget);
        let count = chunks.len();
        self.versions.insert(path.to_owned(), Arc::new(versions));
        for (index, chunk) in chunks.into_iter().enumerate() {
            let piece = Piece {
                path: path.to_owned(),
                label: label(&file),
                language: file.language.clone(),
                text: chunk.text,
                clipped_lines: chunk.clipped_lines,
                last: index.saturating_add(1) == count,
            };
            if let Some(full) = self.grouper.add(piece) {
                self.ready.push_back(full);
            }
        }
    }

    fn unreadable(&mut self, path: &str, why: &str) {
        tracing::debug!(%path, %why, "A review pass left a file unread");
        self.pending.unreadable_files = self.pending.unreadable_files.saturating_add(1);
        self.finished.push(path.to_owned());
    }

    /// One call: asks about `unit`, checks the answer, writes what passes.
    async fn run_unit(&mut self, unit: Vec<Piece>) -> Result<UnitOutcome> {
        let mut delta = std::mem::take(&mut self.pending);
        let mut finished = std::mem::take(&mut self.finished);
        if self.summary.calls >= PASS_MAX_CALLS {
            self.stop = Some(Stop::CallLimit);
            return Ok(self.settled(finished, delta));
        }
        match repository::review_with_latest(&self.service.database, &self.review).await? {
            None => {
                self.stop = Some(Stop::ReviewGone);
                return Ok(self.settled(finished, delta));
            }
            Some((_, latest)) if latest.id != self.snapshot => {
                self.stop = Some(Stop::RoundReplaced(latest.sequence));
                return Ok(self.settled(finished, delta));
            }
            Some(_) => {}
        }
        let clipped = unit.iter().filter(|piece| piece.clipped_lines > 0).count();
        delta.clipped = delta
            .clipped
            .saturating_add(u32::try_from(clipped).unwrap_or(u32::MAX));

        let question = prompt::review(&self.title, self.round, &unit);
        let answered = self
            .ask(&self.review_system, &question, reply::findings, &mut delta)
            .await?;
        if answered.is_none() {
            // Whichever piece of a file this was, part of the file was not read.
            self.unanswered
                .extend(unit.iter().map(|piece| piece.path.clone()));
        }
        // A file is finished with its last piece, and was read if every piece
        // of it was answered.
        let last: Vec<String> = unit
            .iter()
            .filter(|piece| piece.last)
            .map(|piece| piece.path.clone())
            .collect();
        for path in &last {
            let counter = if self.unanswered.remove(path) {
                &mut delta.unanswered_files
            } else {
                &mut delta.reviewed
            };
            *counter = counter.saturating_add(1);
        }
        finished.extend(last.iter().cloned());
        let Some(answer) = answered else {
            self.forget(&last);
            return Ok(self.settled(finished, delta));
        };

        let drafts = self.checked(&unit, answer, &mut delta);
        self.forget(&last);
        let existing = self.service.discussions(&self.review, None).await?;
        let mut fresh: Vec<Prepared> = Vec::new();
        for draft in drafts {
            if draft::is_duplicate(&existing, &draft)
                || fresh
                    .iter()
                    .any(|earlier| draft::says_the_same(earlier, &draft))
            {
                delta.duplicates = delta.duplicates.saturating_add(1);
            } else {
                fresh.push(draft);
            }
        }
        let mut drafts = fresh;
        if self.verify && !drafts.is_empty() {
            drafts = self.second_look(drafts, &mut delta).await?;
        }
        // Once the model has answered, what it said is written whole and the
        // call's checkpoint saved, even when the pass is cancelled meanwhile:
        // the job stops at the next step.
        for draft in &drafts {
            match self
                .service
                .write_draft(&self.review, &self.conversation_id, draft)
                .await
            {
                Ok(_) => delta.drafted = delta.drafted.saturating_add(1),
                Err(error) => delta.refuse(&error.to_string()),
            }
        }
        Ok(self.settled(finished, delta))
    }

    /// Lets go of the versions of files that are finished: nothing is asked of
    /// them again, and a pass of a few hundred files would otherwise hold every
    /// one it read, both sides, until it ended.
    fn forget(&mut self, paths: &[String]) {
        for path in paths {
            self.versions.remove(path);
        }
    }

    /// A step's outcome, added to what the pass has done.
    fn settled(&mut self, finished: Vec<String>, delta: PassSummary) -> UnitOutcome {
        self.summary.absorb(&delta);
        UnitOutcome { finished, delta }
    }

    /// What the model's comments are once each has passed its checks: the
    /// drafts that can be written, and a count of those that cannot.
    fn checked(
        &self,
        unit: &[Piece],
        answer: Vec<std::result::Result<Finding, String>>,
        delta: &mut PassSummary,
    ) -> Vec<Prepared> {
        let mut here: Vec<&str> = unit.iter().map(|piece| piece.path.as_str()).collect();
        here.dedup();
        let mut drafts = Vec::new();
        for item in answer {
            let finding = match item {
                Ok(finding) => finding,
                Err(why) => {
                    delta.refuse(&format!("a comment was dropped because {why}"));
                    continue;
                }
            };
            match self.check(&here, &finding) {
                Ok(draft) => drafts.push(draft),
                Err(why) => delta.refuse(&why),
            }
        }
        drafts
    }

    /// One comment through the checks, with the reason it fails them.
    fn check(&self, here: &[&str], finding: &Finding) -> std::result::Result<Prepared, String> {
        let path = match (&finding.path, here) {
            (Some(path), _) => path.as_str(),
            (None, [only]) => *only,
            (None, _) => return Err("a comment did not say which file it is about".to_owned()),
        };
        if !here.contains(&path) {
            return Err(format!(
                "a comment named {path}, which was not among the files it was asked about"
            ));
        }
        let versions = self
            .versions
            .get(path)
            .ok_or_else(|| format!("{path} was not read"))?;
        let word = finding.side.as_str();
        let version = versions.side(finding.side).ok_or_else(|| {
            format!("a comment named the {word} version of {path}, which has none")
        })?;
        let repo_path = RepoPath::parse(path).map_err(|error| error.to_string())?;
        draft::prepare(&self.snapshot, &repo_path, finding, version)
            .map_err(|error| format!("{path}: {error}"))
    }

    /// Asks the model whether each draft is true of its lines, and keeps those
    /// it says to keep. The drafts are asked about a few at a time, so a check
    /// is no larger than a call to read changes. A draft it did not decide, or
    /// all of a batch when it could not be read, is not written.
    async fn second_look(
        &self,
        drafts: Vec<Prepared>,
        delta: &mut PassSummary,
    ) -> Result<Vec<Prepared>> {
        let sizes: Vec<usize> = drafts.iter().map(Prepared::size).collect();
        let mut waiting = drafts.into_iter();
        let mut kept = Vec::new();
        for count in plan::verify_batches(&sizes, self.budget) {
            let batch: Vec<Prepared> = waiting.by_ref().take(count).collect();
            kept.extend(self.check_drafts(batch, delta).await?);
        }
        Ok(kept)
    }

    /// One check: the model's verdict on each of `drafts`.
    async fn check_drafts(
        &self,
        drafts: Vec<Prepared>,
        delta: &mut PassSummary,
    ) -> Result<Vec<Prepared>> {
        let asked = drafts.len();
        let count = u32::try_from(asked).unwrap_or(u32::MAX);
        // A pass that has made its calls asks no more: what is left unchecked
        // is not written, and says so.
        if self.summary.calls.saturating_add(delta.calls) >= PASS_MAX_CALLS {
            delta.unverified = delta.unverified.saturating_add(count);
            return Ok(Vec::new());
        }
        let question = prompt::verify(&self.title, self.round, &drafts);
        let answer = self
            .ask(
                &self.verify_system,
                &question,
                |text| reply::verdicts(text, asked),
                delta,
            )
            .await?;
        let Some(verdicts) = answer else {
            delta.unverified = delta.unverified.saturating_add(count);
            return Ok(Vec::new());
        };
        let mut kept = Vec::new();
        for (index, draft) in drafts.into_iter().enumerate() {
            let number = index.saturating_add(1);
            // The last word on a draft is the last verdict that names it.
            match verdicts.iter().rev().find(|verdict| verdict.n == number) {
                Some(verdict) if verdict.keep => kept.push(draft),
                Some(_) => delta.dropped = delta.dropped.saturating_add(1),
                None => delta.unverified = delta.unverified.saturating_add(1),
            }
        }
        Ok(kept)
    }

    /// Asks `question` under `system` and reads the answer with `parse`; once
    /// more, with a correction, when it cannot be read. `None` when it cannot
    /// be read the second time either, or the pass has no calls left to ask it
    /// again with. A call that is waiting on the model is dropped the moment
    /// the pass is cancelled: it has written nothing.
    async fn ask<T>(
        &self,
        system: &str,
        question: &str,
        parse: impl Fn(&str) -> std::result::Result<T, Unreadable>,
        delta: &mut PassSummary,
    ) -> Result<Option<T>> {
        let context = [format!("system: {system}")];
        for attempt in 0..2 {
            let asked = if attempt == 0 {
                question.to_owned()
            } else {
                format!("{question}{}", prompt::CORRECTION)
            };
            let call = complete_text(
                self.llm.as_ref(),
                &asked,
                &context,
                TextCall {
                    // Batch reading nobody watches token by token: a chat turn
                    // waiting on the same model goes first.
                    priority: InferencePriority::Background,
                    cancel: Some(self.cancel.clone()),
                    cache_key: None,
                    no_time_limit: true,
                },
            );
            let answer = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(stopped()),
                answer = call => answer?,
            };
            delta.calls = delta.calls.saturating_add(1);
            if let Ok(parsed) = parse(&answer) {
                return Ok(Some(parsed));
            }
            if self.summary.calls.saturating_add(delta.calls) >= PASS_MAX_CALLS {
                break;
            }
        }
        Ok(None)
    }
}

/// What a step says when the pass was cancelled before it could finish: the
/// job that holds the token ends as stopped, whatever the step says.
fn stopped() -> AppError {
    AppError::Cancelled("The review was stopped.".to_owned())
}

/// A file as the model's question names it: `M src/a.rs +12 −3`.
fn label(file: &FileChangeDto) -> String {
    let kind = ChangeKind::from(file.status);
    let name = match (&file.old_path, kind) {
        (Some(old), ChangeKind::Renamed | ChangeKind::Copied) => {
            format!("{old} → {}", file.path)
        }
        _ => file.path.clone(),
    };
    match (file.added, file.removed) {
        (Some(added), Some(removed)) => format!("{} {name} +{added} −{removed}", kind.letter()),
        _ => format!("{} {name}", kind.letter()),
    }
}
