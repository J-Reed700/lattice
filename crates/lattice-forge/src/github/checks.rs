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
use crate::client::{with_page, Conditional, PAGES_BODY_LIMIT};
use crate::common::PER_PAGE;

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
        let page = match self
            .client
            .get_json_page_etag::<CheckRuns>(url.clone(), seen)
            .await
        {
            Ok(Conditional::NotModified) => return Source::NotModified,
            Ok(Conditional::Modified { value, .. }) => value,
            Err(error) => {
                tracing::debug!(%error, "check runs could not be read");
                return Source::Unavailable;
            }
        };
        let etag = page.etag;
        let mut multi_page = page.next.is_some();
        let total = usize::try_from(page.value.total_count).unwrap_or(usize::MAX);
        let mut runs: Vec<CheckRun> = page.value.check_runs;
        let mut next = page.next;
        let mut read = page.size;
        let mut seen_pages = std::collections::HashSet::from([1u32]);
        while runs.len() < total {
            let Some(next_page) = next.filter(|p| seen_pages.insert(*p)) else {
                break;
            };
            if read >= PAGES_BODY_LIMIT {
                break;
            }
            multi_page = true;
            match self
                .client
                .get_json_page::<CheckRuns>(with_page(&url, next_page))
                .await
            {
                Ok(more) if !more.value.check_runs.is_empty() => {
                    runs.extend(more.value.check_runs);
                    read = read.saturating_add(more.size);
                    next = more.next;
                }
                _ => break,
            }
        }
        if runs.len() < total {
            return Source::Incomplete;
        }
        // Only a single-page response's ETag covers every run; page 1's ETag
        // stays unchanged when runs on page 2+ update with constant total_count.
        let etag = (!multi_page).then_some(etag).flatten();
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
        let page = match self
            .client
            .get_json_page_etag::<CombinedStatus>(url.clone(), seen)
            .await
        {
            Ok(Conditional::NotModified) => return Source::NotModified,
            Ok(Conditional::Modified { value, .. }) => value,
            Err(error) => {
                tracing::debug!(%error, "commit statuses could not be read");
                return Source::Unavailable;
            }
        };
        let etag = page.etag;
        let mut multi_page = page.next.is_some();
        let total = usize::try_from(page.value.total_count).unwrap_or(usize::MAX);
        let mut statuses: Vec<StatusItem> = page.value.statuses;
        let mut next = page.next;
        let mut read = page.size;
        let mut seen_pages = std::collections::HashSet::from([1u32]);
        while statuses.len() < total {
            let Some(next_page) = next.filter(|p| seen_pages.insert(*p)) else {
                break;
            };
            if read >= PAGES_BODY_LIMIT {
                break;
            }
            multi_page = true;
            match self
                .client
                .get_json_page::<CombinedStatus>(with_page(&url, next_page))
                .await
            {
                Ok(more) if !more.value.statuses.is_empty() => {
                    statuses.extend(more.value.statuses);
                    read = read.saturating_add(more.size);
                    next = more.next;
                }
                _ => break,
            }
        }
        if statuses.len() < total {
            return Source::Incomplete;
        }
        let etag = (!multi_page).then_some(etag).flatten();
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
