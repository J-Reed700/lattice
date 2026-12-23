//! Mappings and limits both adapters share, so the two produce the same
//! domain values from the same facts.

use std::fmt;

use lattice_core::application::ports::forge::{ForgeUser, ReviewerStatus, TimelineItem};
use lattice_core::application::ports::git_repository::{CommitSummary, Signature};
use lattice_core::domain::git_review::forge::ReviewerVerdict;
use lattice_core::domain::git_review::{
    ChangeRequestRef, CommitId, ForgeHost, ForgeKind, RepoPath,
};
use lattice_core::shared::error::{AppError, Result};
use reqwest::Url;
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use crate::timestamps::parse_ms;

/// A list is asked for 100 at a time, the most both forges give.
pub(crate) const PER_PAGE: &str = "100";
/// External API rate-limit & interactive picker guard: MR list queries fetch at
/// most 2 pages (200 most recently updated items) per request, while server-side
/// `search`, `author_id`, and `reviewer_id` parameters filter the full repository.
pub(crate) const LIST_PAGES: usize = 2;
/// How many blob-id lookups run at once.
pub(crate) const LOOKUP_CONCURRENCY: usize = 6;
/// Commits less than this far apart in time are one push in the timeline.
const PUSH_GAP_MS: i64 = 60 * 60 * 1_000;

/// A commit id the forge sent, or an error that says the forge sent
/// something Lattice can't use.
pub(crate) fn commit_id(kind: ForgeKind, value: &str) -> Result<CommitId> {
    CommitId::parse(value).map_err(|_| unusable(kind, "a commit id"))
}

/// A file path the forge sent.
pub(crate) fn repo_path(kind: ForgeKind, value: &str) -> Result<RepoPath> {
    RepoPath::parse(value).map_err(|_| unusable(kind, "a file path"))
}

/// The directory a path is in; empty at the top.
pub(crate) fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

pub(crate) fn unusable(kind: ForgeKind, what: &str) -> AppError {
    AppError::InvalidData(format!(
        "{} sent {what} Lattice can't use",
        kind.display_name()
    ))
}

/// The change request must be on the host this adapter talks to.
pub(crate) fn same_host(host: &ForgeHost, cr: &ChangeRequestRef) -> Result<()> {
    if &cr.host == host {
        return Ok(());
    }
    Err(AppError::InvalidInput(format!(
        "That change request is on {}, not {host}",
        cr.host
    )))
}

/// A page's address as a host sent it, kept only when a link may open it:
/// `http` or `https`, with a host. Anything else a host can put in a field
/// (`javascript:`, `file:`, `data:`, `asset:`) is no address here, since the
/// page makes a link of it.
pub(crate) fn web_address(address: &str) -> Option<String> {
    let address = address.trim();
    let url = Url::parse(address).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .then(|| address.to_owned())
}

/// `deserialize_with` for an optional field holding a page's address: what
/// [`web_address`] keeps, else nothing. Every address a forge sends that
/// reaches a link goes through here, where the answer is read.
pub(crate) fn web_address_field<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(deserializer)?.and_then(|address| web_address(&address)))
}

/// A short, stable digest of any value with a `Debug` form: what a
/// forge without ETags uses to tell whether an answer is the one it gave
/// last time. Built from the derived `Debug` text, so it changes whenever any
/// field does, and (at worst) once when Lattice itself changes.
pub(crate) fn digest_of<T: fmt::Debug>(value: &T) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{value:?}").as_bytes());
    hex::encode(hasher.finalize())
}

/// A commit message's first line.
pub(crate) fn subject_of(message: &str) -> String {
    message.lines().next().unwrap_or_default().trim().to_owned()
}

/// A forge timestamp as Unix milliseconds. A missing or unreadable one is 0,
/// which sorts first and shows as the epoch rather than losing the item.
pub(crate) fn millis(value: Option<&str>) -> i64 {
    value.and_then(parse_ms).unwrap_or_else(|| {
        tracing::debug!("a forge item had no readable time");
        0
    })
}

/// The user shown for an author the forge no longer has (a deleted account).
pub(crate) fn ghost() -> ForgeUser {
    ForgeUser {
        login: "ghost".to_owned(),
        name: None,
        avatar_url: None,
        web_url: None,
    }
}

/// Each reviewer's standing: reviews in the order they were given, so a
/// comment doesn't take back an approval, then those still asked, who are
/// waiting again whatever they said before.
pub(crate) fn reviewer_statuses(
    reviews: impl IntoIterator<Item = (ForgeUser, ReviewerVerdict)>,
    requested: impl IntoIterator<Item = ForgeUser>,
) -> Vec<ReviewerStatus> {
    let mut statuses: Vec<ReviewerStatus> = Vec::new();
    for (user, verdict) in reviews {
        match statuses
            .iter_mut()
            .find(|status| status.user.login == user.login)
        {
            Some(status) => status.verdict = ReviewerVerdict::after(Some(status.verdict), verdict),
            None => statuses.push(ReviewerStatus {
                user,
                verdict: ReviewerVerdict::after(None, verdict),
            }),
        }
    }
    for user in requested {
        match statuses
            .iter_mut()
            .find(|status| status.user.login == user.login)
        {
            Some(status) => status.verdict = ReviewerVerdict::Requested,
            None => statuses.push(ReviewerStatus {
                user,
                verdict: ReviewerVerdict::Requested,
            }),
        }
    }
    statuses
}

/// The commits as pushes: commits made within an hour of the one before
/// them are one `Commits` entry, dated by its newest commit. `commits` may
/// come in either order.
pub(crate) fn pushes(commits: &[CommitSummary]) -> Vec<TimelineItem> {
    let mut ordered: Vec<&CommitSummary> = commits.iter().collect();
    ordered.sort_by_key(|commit| commit.author.at);
    let mut items: Vec<TimelineItem> = Vec::new();
    let mut last_at: Option<i64> = None;
    for commit in ordered {
        let at = commit.author.at;
        let joins_previous = last_at.is_some_and(|previous| at - previous < PUSH_GAP_MS);
        last_at = Some(at);
        if joins_previous {
            if let Some(TimelineItem::Commits {
                count,
                head,
                at: group_at,
            }) = items.last_mut()
            {
                *count = count.saturating_add(1);
                *head = commit.id.clone();
                *group_at = at;
                continue;
            }
        }
        items.push(TimelineItem::Commits {
            count: 1,
            head: commit.id.clone(),
            at,
        });
    }
    items
}

/// A commit's author as a signature.
pub(crate) fn signature(name: Option<&str>, email: Option<&str>, at: Option<&str>) -> Signature {
    Signature {
        name: name.unwrap_or_default().to_owned(),
        email: email.unwrap_or_default().to_owned(),
        at: millis(at),
    }
}

/// Timeline items oldest first; items with the same time keep their order.
pub(crate) fn sort_timeline(items: &mut [TimelineItem]) {
    items.sort_by_key(timeline_time);
}

fn timeline_time(item: &TimelineItem) -> i64 {
    match item {
        TimelineItem::Comment { at, .. }
        | TimelineItem::Review { at, .. }
        | TimelineItem::Commits { at, .. }
        | TimelineItem::State { at, .. } => *at,
    }
}

#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;
