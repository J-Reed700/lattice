//! Talking to a code host (docs/design/2026-12-11-review.md §11.3): the
//! forge registry and one forge's API, async because every call is network
//! I/O.
//!
//! A forge is GitHub or GitLab. The review feature sees only these ports and
//! forge-neutral values: a change request is a change request, a thread is a
//! thread, a position is a [`DiffPosition`]. How either forge spells any of
//! that (REST or GraphQL, `line_code`, suggestion fences, authentication)
//! belongs to the adapter, and no token ever crosses this boundary: an
//! adapter reads its own credentials and no value, error or `Debug` text in
//! this module can carry one.
//!
//! Errors are `AppError`, with messages written for the person who will read
//! them. A forge that asks us to slow down is a [`RateLimited`]; a head that
//! moved before a write is an `AppError::Conflict`; a missing or refused
//! token is an `AppError::HttpStatus` of 401 or 403.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::application::ports::git_repository::{ChangeSet, CommitSummary, FileText, ReadLimits};
use crate::domain::git_review::forge::{
    ChangeRequestRef, ChangeRequestState, ChecksState, ForgeCapabilities, ForgeHost, ForgeKind,
    ReviewVerdict, ReviewerVerdict,
};
use crate::domain::git_review::forge_position::DiffPosition;
use crate::domain::git_review::{CommitId, LineSpan, ProjectPath, RepoPath};
use crate::shared::error::{AppError, Result};

/// The forges Lattice has been given a host and a token for.
pub trait ForgeRegistryPort: Send + Sync {
    /// The configured forge serving `url` (a remote URL, SSH or HTTPS, or the
    /// web URL of a change request) and the project and number it names.
    /// `None` when no configured host serves it. Reads no network.
    fn resolve_url(&self, url: &str) -> Option<ForgeLocation>;

    /// The forge for a configured host name.
    fn forge(&self, host: &str) -> Option<Arc<dyn ForgePort>>;
}

/// A code host as the user configured it (design §11.8): what the registry
/// needs to talk to it, and nothing secret. Its token is in the keychain
/// under [`token_service`], read by the adapter on every request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeHostSettings {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    /// The API's address: `https://api.github.com`, `https://HOST/api/v3`
    /// for a GitHub Enterprise server, `https://HOST/api/v4` for GitLab.
    pub api_base: String,
    /// The website's address, for links.
    pub web_base: String,
    /// Other names the host goes by, such as SSH config aliases.
    pub aliases: Vec<String>,
    /// Nothing is ever published to a read-only host.
    pub read_only: bool,
}

/// Builds the registry of the configured hosts. The composition root
/// implements it over the adapter crate, so the feature that owns the hosts
/// never names the crate.
pub trait ForgeRegistryFactory: Send + Sync {
    /// Whether `host` can be used as configured; the reason, written for the
    /// person, when it can't.
    fn validate(&self, host: &ForgeHostSettings) -> Result<()>;

    /// A registry over `hosts`. A host that can't be used is left out (and
    /// logged), so one bad row never takes the others down. Built again
    /// whenever a host is saved or removed.
    fn build(&self, hosts: Vec<ForgeHostSettings>) -> Arc<dyn ForgeRegistryPort>;
}

/// The keychain entry a host's token is kept under (design §11.8). Never a
/// database column, a log line or an error.
pub fn token_service(host: &ForgeHost) -> String {
    format!("git-review:forge:{host}")
}

/// Read-only forge metadata, listing, file reading, threads, and timeline.
#[async_trait]
pub trait ForgeReadPort: Send + Sync + fmt::Debug {
    fn kind(&self) -> ForgeKind;

    /// What the host lets a review do, with the host's read-only setting
    /// already applied.
    fn capabilities(&self) -> ForgeCapabilities;

    /// Who the token belongs to, asked of the forge every time: the way to
    /// test a token that was just saved, changed or removed.
    async fn whoami(&self) -> Result<ForgeUser>;

    /// Change requests of a project, newest activity first, at most a page
    /// of the forge's own (100).
    async fn list(
        &self,
        project: &ForgeProject,
        query: &ChangeRequestQuery,
    ) -> Result<Vec<ChangeRequestSummary>>;

    /// The change request, or `NotModified` when nothing the Overview shows
    /// (the request itself, its reviewers, its checks) changed since `seen`.
    async fn get(&self, cr: &ChangeRequestRef, seen: &Validators)
        -> Result<Fetched<ChangeRequest>>;

    /// The changed files between `revisions.base` and `revisions.head`, with
    /// each side's blob id, in the forge's order. Marked `truncated` when the
    /// forge's list ends before the change request's files do.
    async fn files(&self, cr: &ChangeRequestRef, revisions: &CrRevisions) -> Result<ChangeSet>;

    /// One file at one commit as text, read through the adapter's content
    /// cache and decoded as a repository read is (design §11.4). `project`
    /// must be on this forge's host: another host's project is refused, not
    /// asked of this one.
    async fn read(
        &self,
        project: &ForgeProject,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<FileText>;

    /// The change request's commits, newest first. Truncated when the forge
    /// held more than the adapter reads.
    async fn commits(&self, cr: &ChangeRequestRef) -> Result<Listing<CommitSummary>>;

    /// The code threads, or `NotModified` when they are the ones `seen` saw.
    /// A list marked truncated is only part of the threads (the newest are
    /// missing): a sync that compares it with what it holds must not treat
    /// what is absent as deleted.
    async fn threads(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<Listing<ForgeThread>>>;

    /// The conversation, oldest first: comments, review verdicts, commits
    /// pushed and state changes. Truncated when the forge held more than the
    /// adapter reads.
    async fn timeline(&self, cr: &ChangeRequestRef) -> Result<Listing<TimelineItem>>;
}

/// Write operations on a forge. Every write is the direct result of a user
/// action (design §13): nothing here runs on its own.
#[async_trait]
pub trait ForgeWritePort: Send + Sync + fmt::Debug {
    /// Posts one comment now: a new thread at its position, or a reply. The
    /// change request's head is fetched first and must still be
    /// `comment`'s head (a new thread only).
    async fn comment_now(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
    ) -> Result<PostedComment>;

    /// Replies to a thread now.
    async fn reply_now(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        body: &str,
    ) -> Result<PostedComment>;

    /// Comments on the change request as a whole.
    async fn post_timeline_comment(
        &self,
        cr: &ChangeRequestRef,
        body: &str,
    ) -> Result<TimelineItem>;

    /// Publishes a review: its comments, its summary and its verdict.
    ///
    /// The change request is fetched first; if its head is no longer
    /// `review.head` nothing is posted and the error is a `Conflict`. Every
    /// comment is then checked as it will be sent (its text, its place): one
    /// that can't be sent as written fails the submission with nothing sent.
    ///
    /// What happens next differs by forge, and is told to the caller by what
    /// it reports. GitLab holds every comment as a draft, visible to nobody
    /// else, and publishes them together once all exist. GitHub has no draft
    /// for a reply or a comment on a whole file, so those are posted first,
    /// one at a time and public at once, each reported through `progress` as
    /// it lands; only when all of them have landed is the review itself sent,
    /// as one request that holds the comments on lines. A failure after the
    /// first of those leaves what landed on the forge: the caller shows it
    /// as published, and retries.
    ///
    /// A comment that already has a forge id is skipped, so a retry after a
    /// partial failure continues from the first comment without one. An
    /// outcome the adapter couldn't see (a request that timed out) is found
    /// again on retry rather than sent twice: the retry looks for what the
    /// first try would have left. Each outcome is reported through
    /// `progress` the moment it is known, so a caller that stops hearing from
    /// the adapter still has every id that landed.
    async fn submit_review(
        &self,
        cr: &ChangeRequestRef,
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview>;

    /// Resolves or reopens a code thread.
    async fn set_resolved(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<()>;
}

/// Unauthenticated remote image proxy for avatars and description images.
#[async_trait]
pub trait ForgeImagePort: Send + Sync + fmt::Debug {
    /// One picture from `url`, for the page to show: an avatar, or an image in
    /// a description (design §13: the page never contacts an outside host,
    /// so the backend fetches what it shows).
    ///
    /// The request carries no token. Only `https` addresses are fetched (plain
    /// `http` only to this machine), never one with a user name or password,
    /// never one that names a machine by number or a local name, and a
    /// redirect is followed only to another such address. Only PNG, JPEG, GIF
    /// and WebP are returned: an SVG can carry script, so it isn't an image
    /// here. At most `limit` bytes; a longer picture is refused, not cut.
    async fn fetch_image(&self, url: &str, limit: u64) -> Result<RemoteImage>;
}

/// One forge's full API, for one host, combining read, write, and image fetch
/// capabilities.
pub trait ForgePort: ForgeReadPort + ForgeWritePort + ForgeImagePort {}

impl<T> ForgePort for T where T: ForgeReadPort + ForgeWritePort + ForgeImagePort {}

/// A picture a forge or a description pointed at, fetched by the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteImage {
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// Where a URL points: the configured host that serves it, the project, and
/// the change request if the URL names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeLocation {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    pub project: ProjectPath,
    pub number: Option<u64>,
}

impl ForgeLocation {
    /// The change request the URL names, if it names one.
    pub fn change_request(&self) -> Option<ChangeRequestRef> {
        ChangeRequestRef::new(self.host.clone(), self.project.clone(), self.number?).ok()
    }
}

/// A project on a configured host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeProject {
    pub host: ForgeHost,
    pub kind: ForgeKind,
    pub path: ProjectPath,
    pub web_url: String,
}

/// A list read from a forge, which may have been cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing<T> {
    /// The first of what the forge holds, oldest first.
    pub items: Vec<T>,
    /// The forge held more than the adapter read, so the newest are missing.
    /// A caller must not take `items` for everything: it must not delete
    /// what isn't in it, nor count it.
    pub truncated: bool,
}

impl<T> Listing<T> {
    /// A list that is all there is.
    pub fn complete(items: Vec<T>) -> Self {
        Self {
            items,
            truncated: false,
        }
    }
}

/// A person on a forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeUser {
    /// The name they sign in with (GitLab's `username`).
    pub login: String,
    /// The name they go by, when they have set one.
    pub name: Option<String>,
    /// A remote image address. The renderer never fetches it (design §13).
    pub avatar_url: Option<String>,
    pub web_url: Option<String>,
}

/// Which change requests to list. Flags combine: a request must satisfy all
/// that are set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeRequestQuery {
    /// Where the token's user has been asked to review.
    pub review_requested: bool,
    /// Opened by the token's user.
    pub mine: bool,
    /// Not merged or closed. Off lists every state.
    pub open: bool,
    /// Words the title or description holds.
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequestSummary {
    pub cr: ChangeRequestRef,
    pub title: String,
    pub author: ForgeUser,
    pub state: ChangeRequestState,
    /// Unix milliseconds.
    pub updated_at: i64,
    /// The token's user has been asked to review it.
    pub review_requested: bool,
}

/// A change request with what the Overview shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeRequest {
    pub summary: ChangeRequestSummary,
    pub description_md: String,
    pub source_branch: String,
    pub target_branch: String,
    pub revisions: CrRevisions,
    pub web_url: String,
    pub labels: Vec<String>,
    pub reviewers: Vec<ReviewerStatus>,
    /// `None` when the forge reports no checks, the token can't read them, or
    /// there are more than can be counted (a count that stopped short would
    /// say "passed" of a request still failing).
    pub checks: Option<ChecksSummary>,
    /// How many commits it has. At least this many when the forge gives no
    /// total and its list was cut short.
    pub commits: u32,
    /// Unix milliseconds.
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerStatus {
    pub user: ForgeUser,
    pub verdict: ReviewerVerdict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksSummary {
    pub state: ChecksState,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    pub web_url: Option<String>,
}

/// The commits a change request is compared by. On GitLab these are
/// `diff_refs`: `base` is the merge base, `start` the target branch's tip,
/// `head` the source's. On GitHub `start` is the base branch tip the API
/// reports, and `base` the merge base from the compare endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrRevisions {
    pub base: CommitId,
    pub start: CommitId,
    pub head: CommitId,
}

/// What a caller must send back to learn whether anything changed: the ETags
/// (or digests, where a forge has none) of what it last read, by endpoint
/// name. Opaque to everything but the adapter that made them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Validators {
    entries: BTreeMap<String, String>,
}

impl Validators {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
        }
    }

    pub fn get(&self, endpoint: &str) -> Option<&str> {
        self.entries.get(endpoint).map(String::as_str)
    }

    pub fn with(mut self, endpoint: impl Into<String>, validator: impl Into<String>) -> Self {
        self.entries.insert(endpoint.into(), validator.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .map(|(endpoint, validator)| (endpoint.as_str(), validator.as_str()))
    }
}

/// An answer to a request that carried [`Validators`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched<T> {
    /// Nothing changed since the validators were made.
    NotModified,
    /// What the forge holds now, with the validators to send next time.
    Fresh(T, Validators),
}

/// A code thread's identity on its forge. The adapter's own spelling (a
/// GraphQL node id on GitHub, a discussion id on GitLab): store it, send it
/// back, don't read it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ForgeThreadId(String);

impl ForgeThreadId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ForgeThreadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A code thread as the forge holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeThread {
    pub id: ForgeThreadId,
    pub url: Option<String>,
    /// Where the thread sits, on [`ForgeThread::commit`]. For a thread the
    /// forge calls outdated this is where it was first made.
    pub position: DiffPosition,
    /// The commit `position` is on. `None` when the forge doesn't say.
    pub commit: Option<CommitId>,
    pub resolved: bool,
    /// The forge says the lines changed since (GitHub's `isOutdated`). That
    /// verdict wins over any re-anchoring (design §11.6).
    pub outdated: bool,
    /// Oldest first; never empty.
    pub comments: Vec<ForgeComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeComment {
    pub id: String,
    pub author: ForgeUser,
    /// Markdown, with the suggestion block taken out.
    pub body: String,
    /// The replacement the comment suggests for its lines, parsed out of
    /// whichever fence the forge uses: the lines it holds, each ending in a
    /// newline. Empty means "delete these lines"; a lone `"\n"` is one blank
    /// line.
    pub suggestion: Option<String>,
    /// The lines of the new version the suggestion replaces, when those are
    /// not the lines of the thread's own position. GitLab's fence
    /// `suggestion:-N+M` on a comment at line L replaces lines `L-N ..= L+M`,
    /// which can reach past the commented lines, so the span is kept beside
    /// the suggestion rather than widening the thread. `None` when there is
    /// no suggestion, and when it replaces the thread's own lines: every
    /// GitHub suggestion, and a GitLab `suggestion` with no range. The lines
    /// are those of the thread's commit.
    pub suggestion_span: Option<LineSpan>,
    /// Unix milliseconds.
    pub created_at: i64,
    pub updated_at: i64,
    pub url: Option<String>,
}

/// One entry in a change request's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineItem {
    Comment {
        id: String,
        author: ForgeUser,
        body_md: String,
        at: i64,
        url: Option<String>,
    },
    /// A review: its verdict and summary. Its inline comments are threads.
    Review {
        author: ForgeUser,
        verdict: ReviewerVerdict,
        body_md: String,
        at: i64,
    },
    /// Commits pushed together.
    Commits { count: u32, head: CommitId, at: i64 },
    /// The change request opened, closed, merged, or turned draft or ready.
    State {
        state: ChangeRequestState,
        by: Option<ForgeUser>,
        at: i64,
    },
}

/// Where an outgoing comment goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutgoingTarget {
    /// A new thread at `position`, computed on `head`.
    Thread {
        position: DiffPosition,
        head: CommitId,
    },
    /// A reply in an existing thread, optionally resolving it afterwards.
    Reply {
        thread: ForgeThreadId,
        resolve_thread: bool,
    },
}

/// A comment on its way to a forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingComment {
    /// The id the caller keeps for it; every outcome is reported under it.
    pub local_id: String,
    /// Markdown, without the suggestion block.
    pub body: String,
    /// The replacement for the position's lines, counted as the domain counts
    /// lines (`text_lines`): a final newline starts no further line, and empty
    /// means "delete these lines". The adapter writes it in the forge's own
    /// fence, and refuses it where the position has no new lines.
    pub suggestion: Option<String>,
    pub target: OutgoingTarget,
    /// The id the forge already gave this comment on an earlier try. A
    /// comment that has one is never posted again.
    pub forge_id: Option<String>,
}

/// A review on its way to a forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingReview {
    /// Which submission this is: the same value across every retry of one
    /// submission, a new value for each new one (a UUID, say). It is how an
    /// adapter recognises a review it already sent (a retry after a lost
    /// answer) without mistaking it for an earlier submission of an equal
    /// review, such as approving again after changes were requested at the
    /// same head. Opaque, not empty, and kept by the caller.
    pub submission: String,
    /// The head the user reviewed; publishing stops if the forge's has moved.
    pub head: CommitId,
    /// The summary, Markdown. May be empty.
    pub body: String,
    /// The forge id the summary already has from an earlier try, if the forge
    /// gives it one (a GitLab draft note). Reported through
    /// [`PublishProgress::summary_landed`].
    pub body_forge_id: Option<String>,
    pub verdict: ReviewVerdict,
    /// Every comment of the review, those already posted included, so the
    /// adapter can tell a retry from a first try.
    pub comments: Vec<OutgoingComment>,
}

/// What a forge answered to one posted comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedComment {
    pub comment: ForgeComment,
    /// Why a reply that was to resolve its thread did not: the reply is on
    /// the forge either way. `None` when it was not asked to resolve, or did.
    pub resolve_error: Option<String>,
    /// The thread it landed in. `None` when the forge did not say and the
    /// adapter could not find it; the next sync pairs the thread by its first
    /// comment's id.
    pub thread: Option<ForgeThreadId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedComment {
    pub local_id: String,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmittedReview {
    /// Comments of this review now on the forge, from this try or an earlier
    /// one.
    pub published: u32,
    /// What didn't go, and why. While any comment has failed the review
    /// itself is not sent (GitLab publishes none of its drafts); on GitHub the
    /// replies and file comments that landed before the failure are public.
    /// Retry to continue.
    pub failed: Vec<FailedComment>,
    /// Replies that were to resolve their threads and did not, with why. The
    /// replies themselves are on the forge; these are not failures to retry.
    pub resolve_errors: Vec<FailedComment>,
    /// Why the summary didn't go, when it failed. Like a failed comment it
    /// stops the review from being sent, and the retry makes it again. On
    /// GitLab the summary is a draft note of its own. On GitHub it is the
    /// review's own body, sent with the verdict and the comments on lines in
    /// one request: when that request fails, each of those comments is in
    /// `failed`, and with none to carry the failure, `summary_error` says so
    /// (after replies or file comments that did land; with none landed the
    /// whole submission is an error instead).
    pub summary_error: Option<String>,
    /// The review reached the forge with its verdict.
    pub verdict_applied: bool,
    /// Why the verdict didn't apply, when the rest of the review did.
    pub verdict_error: Option<String>,
    pub url: Option<String>,
}

/// Hears each outgoing comment's outcome as soon as it is known, so a
/// partial failure leaves the caller with every id that landed.
pub trait PublishProgress: Send + Sync {
    fn landed(&self, local_comment_id: &str, forge_id: &str);
    fn failed(&self, local_comment_id: &str, error: &str);
    /// The review's summary is on the forge, under `forge_id`. Its own call,
    /// since it is no comment of the review: a retry hands the id back as
    /// [`OutgoingReview::body_forge_id`]. A summary that failed is told in
    /// [`SubmittedReview::summary_error`].
    fn summary_landed(&self, forge_id: &str);
}

/// A forge asked Lattice to slow down. Converted to
/// `AppError::RateLimitExceeded`, whose message says how long to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimited {
    pub kind: ForgeKind,
    /// How long the forge said to wait; `None` when it didn't.
    pub retry_after: Option<Duration>,
}

impl RateLimited {
    /// The message for the person: no trailing period, since the error's own
    /// text adds one.
    pub fn message(&self) -> String {
        let forge = self.kind.display_name();
        match self.retry_after {
            Some(wait) => format!(
                "{forge} asked Lattice to slow down; try again in {}",
                wait_in_words(wait)
            ),
            None => format!("{forge} asked Lattice to slow down; try again in a minute"),
        }
    }
}

impl From<RateLimited> for AppError {
    fn from(limited: RateLimited) -> Self {
        AppError::RateLimitExceeded(limited.message())
    }
}

/// "1 second", "40 seconds", "2 minutes": rounded up, never "0 seconds".
fn wait_in_words(wait: Duration) -> String {
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    let seconds = seconds.max(1);
    if seconds <= 90 {
        let unit = if seconds == 1 { "second" } else { "seconds" };
        format!("{seconds} {unit}")
    } else {
        let minutes = seconds.div_ceil(60);
        format!("{minutes} minutes")
    }
}

#[cfg(test)]
#[path = "forge_tests.rs"]
mod tests;
