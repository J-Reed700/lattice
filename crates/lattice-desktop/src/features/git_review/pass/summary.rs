//! What a pass did, and how it says so (design §10.9).
//!
//! A pass that ends says what it read, what it wrote and what it left out, in
//! the one message the job's status carries. Every bound it hit is in that
//! message: nothing a pass cut, skipped or gave up on is left for the person to
//! find out from what is missing.

use super::plan::{PASS_MAX_CALLS, PASS_MAX_FILES};
use serde::{Deserialize, Serialize};

/// The most distinct reasons a summary keeps for refused drafts.
const REASONS_KEPT: usize = 3;

/// Counts of what a pass did, kept with each finished call so a pass that
/// stops and starts again adds to what it had.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PassSummary {
    /// Files read and answered for.
    pub reviewed: u32,
    /// Files whose changes could not be read (the round's file moved on, or
    /// has no text).
    pub unreadable_files: u32,
    /// Files in a call whose answer could not be read, even asked again.
    pub unanswered_files: u32,
    /// Model calls made, the checks of drafts included.
    pub calls: u32,
    /// Drafts written.
    pub drafted: u32,
    /// Drafts the review already had.
    pub duplicates: u32,
    /// Comments that failed a check, or could not be written.
    pub refused: u32,
    /// Drafts the second look dropped.
    pub dropped: u32,
    /// Drafts the second look did not decide, so none was written.
    pub unverified: u32,
    /// Changes too large for one call, cut to fit.
    pub clipped: u32,
    /// Why drafts were refused: the first few distinct reasons.
    pub refusals: Vec<String>,
}

impl PassSummary {
    /// Adds what `other` did.
    pub fn absorb(&mut self, other: &PassSummary) {
        self.reviewed = self.reviewed.saturating_add(other.reviewed);
        self.unreadable_files = self.unreadable_files.saturating_add(other.unreadable_files);
        self.unanswered_files = self.unanswered_files.saturating_add(other.unanswered_files);
        self.calls = self.calls.saturating_add(other.calls);
        self.drafted = self.drafted.saturating_add(other.drafted);
        self.duplicates = self.duplicates.saturating_add(other.duplicates);
        self.refused = self.refused.saturating_add(other.refused);
        self.dropped = self.dropped.saturating_add(other.dropped);
        self.unverified = self.unverified.saturating_add(other.unverified);
        self.clipped = self.clipped.saturating_add(other.clipped);
        for reason in &other.refusals {
            self.refuse_for(reason);
        }
    }

    /// Counts a refused comment and keeps its reason if it is a new one.
    pub fn refuse(&mut self, reason: &str) {
        self.refused = self.refused.saturating_add(1);
        self.refuse_for(reason);
    }

    fn refuse_for(&mut self, reason: &str) {
        if self.refusals.len() < REASONS_KEPT && !self.refusals.iter().any(|kept| kept == reason) {
            self.refusals.push(reason.to_owned());
        }
    }
}

/// Why a pass ended before it had read every file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The review made a new round, which the drafts cannot be placed on;
    /// carries the round it is at.
    RoundReplaced(u32),
    /// The review was deleted.
    ReviewGone,
    /// [`PASS_MAX_CALLS`] model calls were made.
    CallLimit,
}

fn files(count: u32) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

fn drafts(count: u32) -> String {
    format!("{count} {}", if count == 1 { "draft" } else { "drafts" })
}

/// The message a pass ends with. `left_out` is how many files the filter showed
/// that it did not read (not text, or past the limit).
pub fn message(summary: &PassSummary, left_out: u32, stop: Option<Stop>) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!(
        "Read {} in {} model {}.",
        files(summary.reviewed),
        summary.calls,
        if summary.calls == 1 { "call" } else { "calls" },
    ));
    parts.push(if summary.drafted == 0 {
        "Wrote no drafts.".to_owned()
    } else {
        format!(
            "Wrote {} for you to accept or dismiss.",
            drafts(summary.drafted)
        )
    });
    if summary.dropped > 0 {
        parts.push(format!(
            "The second look dropped {}.",
            drafts(summary.dropped)
        ));
    }
    if summary.unverified > 0 {
        parts.push(format!(
            "{} could not be checked, so none of them was written.",
            drafts(summary.unverified)
        ));
    }
    if summary.refused > 0 {
        let why = if summary.refusals.is_empty() {
            String::new()
        } else {
            format!(" ({})", summary.refusals.join("; "))
        };
        parts.push(format!(
            "{} {} refused{why}.",
            summary.refused,
            if summary.refused == 1 {
                "comment was"
            } else {
                "comments were"
            }
        ));
    }
    if summary.duplicates > 0 {
        parts.push(format!("{} already drafted.", drafts(summary.duplicates)));
    }
    if summary.unreadable_files > 0 {
        parts.push(format!(
            "{} could not be read.",
            files(summary.unreadable_files)
        ));
    }
    if summary.unanswered_files > 0 {
        parts.push(format!(
            "The model's answer for {} could not be read.",
            files(summary.unanswered_files)
        ));
    }
    if summary.clipped > 0 {
        parts.push(format!(
            "{} {} too large for one call and was cut.",
            summary.clipped,
            if summary.clipped == 1 {
                "change was"
            } else {
                "changes were"
            }
        ));
    }
    if left_out > 0 {
        parts.push(format!(
            "{} not read: binary, generated or submodule files, and any past the limit of \
             {PASS_MAX_FILES} files for one pass.",
            files(left_out)
        ));
    }
    match stop {
        Some(Stop::RoundReplaced(round)) => parts.push(format!(
            "Stopped early: the review moved on to round {round}, which these drafts can't be placed on."
        )),
        Some(Stop::ReviewGone) => parts.push("Stopped early: the review was deleted.".to_owned()),
        Some(Stop::CallLimit) => parts.push(format!(
            "Stopped early at the limit of {PASS_MAX_CALLS} model calls for one pass."
        )),
        None => {}
    }
    parts.join(" ")
}

#[cfg(test)]
#[path = "summary_tests.rs"]
mod tests;
