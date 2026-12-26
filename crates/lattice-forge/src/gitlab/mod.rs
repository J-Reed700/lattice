//! GitLab: merge requests over REST v4.
//!
//! GitLab keeps everything a review is about behind one REST API, with the
//! project named by its URL-encoded path (`group%2Fsub%2Fproject`). What it
//! does not hand over directly, and how this adapter gets it:
//!
//! - **The merge base** is `diff_refs.base_sha` of the merge request itself,
//!   with the target branch's tip as `start_sha`.
//! - **Blob ids** of a file's two sides come from directory listings of the
//!   repository tree at the base and head commits, so a file's identity is
//!   the same git blob id a local read would give.
//! - **No ETags are relied on.** A merge request and its threads are read
//!   with plain requests, and "not modified" is decided by comparing what was
//!   read with what the caller saw last (a digest of the mapped value).
//! - **A review's comments** are draft notes, created one at a time with
//!   each id recorded as it lands and then published together, so a retry
//!   after a partial failure continues from the first comment without one
//!   (design §11.7).
//! - **A comment on several lines** is refused by some GitLab versions; the
//!   adapter then posts it on the last line with the span quoted, and stops
//!   offering ranges for the host.
//!
//! GitLab's REST API has no "request changes" verdict, so that capability is
//! never offered. The adapter holds no token: the client asks for it on every
//! request.

mod reading;
mod threads;
mod wire;
mod writing;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestQuery, ChangeRequestSummary, CrRevisions, Fetched, ForgeImagePort,
    ForgeProject, ForgeReadPort, ForgeThread, ForgeThreadId, ForgeUser, ForgeWritePort, Listing,
    OutgoingComment, OutgoingReview, PostedComment, PublishProgress, RemoteImage, SubmittedReview,
    TimelineItem, Validators,
};
use lattice_core::application::ports::git_repository::{
    ChangeSet, CommitSummary, FileText, ReadLimits,
};
use lattice_core::domain::git_review::forge::ForgeCapabilities;
use lattice_core::domain::git_review::{ChangeRequestRef, CommitId, ForgeKind, RepoPath};
use lattice_core::shared::error::Result;

use crate::cache::ContentCache;
use crate::client::ApiClient;
use crate::images;

/// The key a merge request's and its threads' digests are kept under in
/// [`Validators`].
const DIGEST: &str = "digest";

/// Who the token belongs to. GitLab filters a list by user id, and shows a
/// reviewer by user name, so both are kept.
#[derive(Debug, Clone)]
struct Me {
    id: u64,
    user: ForgeUser,
}

pub(crate) struct GitlabForge {
    client: Arc<ApiClient>,
    cache: Arc<ContentCache>,
    /// The website's address, for links the API doesn't give.
    web_base: String,
    /// Who the token belongs to, keyed by SHA-256 digest of the token it was
    /// fetched for so token rotation invalidates the cached identity.
    me: parking_lot::Mutex<Option<([u8; 32], Me)>>,
    /// Whether this host takes a comment on several lines. Turns false the
    /// first time it refuses one (design §11.5), and stays so.
    multi_line: AtomicBool,
}

impl GitlabForge {
    pub(crate) fn new(client: Arc<ApiClient>, cache: Arc<ContentCache>, web_base: String) -> Self {
        Self {
            client,
            cache,
            web_base,
            me: parking_lot::Mutex::new(None),
            multi_line: AtomicBool::new(true),
        }
    }

    /// A merge request's page, which its notes' links hang from.
    fn mr_url(&self, cr: &ChangeRequestRef) -> String {
        format!(
            "{}/{}/-/merge_requests/{}",
            self.web_base, cr.project, cr.number
        )
    }
}

impl fmt::Debug for GitlabForge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitlabForge")
            .field("host", &self.client.host().as_str())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl ForgeReadPort for GitlabForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitLab
    }

    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities {
            approve: true,
            // GitLab's REST API has no way to ask for changes.
            request_changes: false,
            resolve_threads: true,
            multi_line: self.multi_line.load(Ordering::Relaxed),
            file_comments: true,
            suggestions: true,
            pending_reviews: true,
            read_only: false,
        }
        .on_host(self.client.read_only())
    }

    async fn whoami(&self) -> Result<ForgeUser> {
        // Never from memory: this is how a saved, changed or removed token is
        // tested.
        self.fetch_me().await.map(|me| me.user)
    }

    async fn list(
        &self,
        project: &ForgeProject,
        query: &ChangeRequestQuery,
    ) -> Result<Vec<ChangeRequestSummary>> {
        self.list_requests(project, query).await
    }

    async fn get(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<ChangeRequest>> {
        self.get_request(cr, seen).await
    }

    async fn files(&self, cr: &ChangeRequestRef, revisions: &CrRevisions) -> Result<ChangeSet> {
        self.list_files(cr, revisions).await
    }

    async fn read(
        &self,
        project: &ForgeProject,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<FileText> {
        self.read_file(project, commit, path, limits).await
    }

    async fn commits(&self, cr: &ChangeRequestRef) -> Result<Listing<CommitSummary>> {
        self.list_commits(cr).await
    }

    async fn threads(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<Listing<ForgeThread>>> {
        self.read_threads(cr, seen).await
    }

    async fn timeline(&self, cr: &ChangeRequestRef) -> Result<Listing<TimelineItem>> {
        self.read_timeline(cr).await
    }
}

#[async_trait]
impl ForgeWritePort for GitlabForge {
    async fn comment_now(
        &self,
        cr: &ChangeRequestRef,
        comment: &OutgoingComment,
    ) -> Result<PostedComment> {
        self.post_comment(cr, comment).await
    }

    async fn reply_now(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        body: &str,
    ) -> Result<PostedComment> {
        self.post_reply(cr, thread, body).await
    }

    async fn post_timeline_comment(
        &self,
        cr: &ChangeRequestRef,
        body: &str,
    ) -> Result<TimelineItem> {
        self.post_conversation_comment(cr, body).await
    }

    async fn submit_review(
        &self,
        cr: &ChangeRequestRef,
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview> {
        self.submit(cr, review, progress).await
    }

    async fn set_resolved(
        &self,
        cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<()> {
        self.resolve_thread(cr, thread, resolved).await
    }
}

#[async_trait]
impl ForgeImagePort for GitlabForge {
    async fn fetch_image(&self, url: &str, limit: u64) -> Result<RemoteImage> {
        images::fetch(&self.client, url, limit).await
    }
}
