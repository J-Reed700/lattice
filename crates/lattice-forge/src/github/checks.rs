//! Where a pull request's checks stand.
//!
//! GitHub has two systems: check runs (Actions and most apps) and the older
//! commit statuses (Jenkins and the like). A pull request can use either or
//! both, so both are read and counted together. Each is a list that can run
//! to several pages, so each is followed to its `total_count`; a list that
//! can't be read whole is not counted at all, since a count that stopped short
//! would say "passed" of a pull request that is failing.
//!
//! Each list is asked with its ETag, so a sync with nothing new is two 304s.

use lattice_core::application::ports::forge::ChecksSummary;
use lattice_core::domain::git_review::forge::ChecksState;
use lattice_core::domain::git_review::CommitId;

use super::wire::{CheckRun, CheckRuns, CombinedStatus, StatusItem};
use super::GithubForge;
use crate::client::{with_page, Conditional};
use crate::common::PER_PAGE;

/// Pages of 100 read of either list.
const CHECK_PAGES: u32 = 10;

/// Checks counted by how they stand.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

impl Counts {
    fn plus(self, other: Self) -> Self {
        Self {
            passed: self.passed.saturating_add(other.passed),
            failed: self.failed.saturating_add(other.failed),
            pending: self.pending.saturating_add(other.pending),
        }
    }

    /// The summary these counts make, if there is anything counted.
    pub(super) fn summary(self) -> Option<ChecksSummary> {
        Some(ChecksSummary {
            state: ChecksState::of(self.passed, self.failed, self.pending)?,
            passed: self.passed,
            failed: self.failed,
            pending: self.pending,
            web_url: None,
        })
    }
}

/// What reading a pull request's checks found.
pub(super) enum Checks {
    /// Nothing that could be read has changed since the ETags it was asked
    /// with. That includes a list the token can't read.
    Unchanged,
    /// What they say now, with the ETags to ask with next time. No summary
    /// when there are no checks, or when a list is too long to count whole.
    Read {
        summary: Option<ChecksSummary>,
        runs_etag: Option<String>,
        status_etag: Option<String>,
    },
}

/// One of the two lists.
enum Source {
    NotModified,
    Read(Counts, Option<String>),
    /// More than can be read, or a page that failed after the first.
    Incomplete,
    /// The token can't read it, or the forge answered an error. Checks are
    /// optional, so this is no reason to fail a read of the pull request.
    Unavailable,
}

impl GithubForge {
    /// The checks of `head`: `seen_runs` and `seen_status` are the ETags of
    /// the last read. A list that changed is counted again with the one that
    /// didn't, so the summary is always of both.
    pub(super) async fn read_checks(
        &self,
        owner: &str,
        repo: &str,
        head: &CommitId,
        seen_runs: Option<&str>,
        seen_status: Option<&str>,
    ) -> Checks {
        let mut runs = self.read_runs(owner, repo, head, seen_runs).await;
        let mut statuses = self.read_statuses(owner, repo, head, seen_status).await;
        let changed = matches!(runs, Source::Read(..) | Source::Incomplete)
            || matches!(statuses, Source::Read(..) | Source::Incomplete);
        if !changed {
            return Checks::Unchanged;
        }
        if matches!(runs, Source::NotModified) {
            runs = self.read_runs(owner, repo, head, None).await;
        }
        if matches!(statuses, Source::NotModified) {
            statuses = self.read_statuses(owner, repo, head, None).await;
        }
        let (counts, runs_etag, status_etag) = match (runs, statuses) {
            (Source::Incomplete, _) | (_, Source::Incomplete) => {
                tracing::debug!("a pull request has more checks than can be counted");
                return Checks::Read {
                    summary: None,
                    runs_etag: None,
                    status_etag: None,
                };
            }
            (runs, statuses) => {
                let (runs_counts, runs_etag) = unpack(runs);
                let (status_counts, status_etag) = unpack(statuses);
                (runs_counts.plus(status_counts), runs_etag, status_etag)
            }
        };
        Checks::Read {
            summary: counts.summary(),
            runs_etag,
            status_etag,
        }
    }

    async fn read_runs(
        &self,
        owner: &str,
        repo: &str,
        head: &CommitId,
        seen: Option<&str>,
    ) -> Source {
        let Ok(url) = self.client.url_with(
            &["repos", owner, repo, "commits", head.as_str(), "check-runs"],
            &[("per_page", PER_PAGE)],
        ) else {
            return Source::Unavailable;
        };
        let (page, etag) = match self
            .client
            .get_json_etag::<CheckRuns>(url.clone(), seen)
            .await
        {
            Ok(Conditional::NotModified) => return Source::NotModified,
            Ok(Conditional::Modified { value, etag }) => (value, etag),
            Err(error) => {
                tracing::debug!(%error, "check runs could not be read");
                return Source::Unavailable;
            }
        };
        let total = usize::try_from(page.total_count).unwrap_or(usize::MAX);
        let mut runs: Vec<CheckRun> = page.check_runs;
        let mut number = 1;
        while runs.len() < total && number < CHECK_PAGES {
            number += 1;
            match self
                .client
                .get_json::<CheckRuns>(with_page(&url, number))
                .await
            {
                Ok(more) if !more.check_runs.is_empty() => runs.extend(more.check_runs),
                _ => break,
            }
        }
        if runs.len() < total {
            return Source::Incomplete;
        }
        Source::Read(counts_of_runs(&runs), etag)
    }

    async fn read_statuses(
        &self,
        owner: &str,
        repo: &str,
        head: &CommitId,
        seen: Option<&str>,
    ) -> Source {
        let Ok(url) = self.client.url_with(
            &["repos", owner, repo, "commits", head.as_str(), "status"],
            &[("per_page", PER_PAGE)],
        ) else {
            return Source::Unavailable;
        };
        let (page, etag) = match self
            .client
            .get_json_etag::<CombinedStatus>(url.clone(), seen)
            .await
        {
            Ok(Conditional::NotModified) => return Source::NotModified,
            Ok(Conditional::Modified { value, etag }) => (value, etag),
            Err(error) => {
                tracing::debug!(%error, "commit statuses could not be read");
                return Source::Unavailable;
            }
        };
        let total = usize::try_from(page.total_count).unwrap_or(usize::MAX);
        let mut statuses: Vec<StatusItem> = page.statuses;
        let mut number = 1;
        while statuses.len() < total && number < CHECK_PAGES {
            number += 1;
            match self
                .client
                .get_json::<CombinedStatus>(with_page(&url, number))
                .await
            {
                Ok(more) if !more.statuses.is_empty() => statuses.extend(more.statuses),
                _ => break,
            }
        }
        if statuses.len() < total {
            return Source::Incomplete;
        }
        Source::Read(counts_of_statuses(&statuses), etag)
    }
}

/// A source's counts and ETag; nothing for one that wasn't read.
fn unpack(source: Source) -> (Counts, Option<String>) {
    match source {
        Source::Read(counts, etag) => (counts, etag),
        Source::NotModified | Source::Incomplete | Source::Unavailable => (Counts::default(), None),
    }
}

/// Check runs counted: success, neutral and skipped pass; every other
/// finished run fails; anything not finished is pending.
pub(super) fn counts_of_runs(runs: &[CheckRun]) -> Counts {
    let mut counts = Counts::default();
    for run in runs {
        let slot = match (run.status.as_str(), run.conclusion.as_deref()) {
            ("completed", Some("success" | "neutral" | "skipped")) => &mut counts.passed,
            ("completed", Some(_)) => &mut counts.failed,
            _ => &mut counts.pending,
        };
        *slot = slot.saturating_add(1);
    }
    counts
}

/// Commit statuses counted: success passes, failure and error fail, and
/// anything else (pending, or a state added later) is still to come.
pub(super) fn counts_of_statuses(statuses: &[StatusItem]) -> Counts {
    let mut counts = Counts::default();
    for status in statuses {
        let slot = match status.state.as_str() {
            "success" => &mut counts.passed,
            "failure" | "error" => &mut counts.failed,
            _ => &mut counts.pending,
        };
        *slot = slot.saturating_add(1);
    }
    counts
}

#[cfg(test)]
#[path = "checks_tests.rs"]
mod tests;
