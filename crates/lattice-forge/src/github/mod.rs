//! GitHub: pull requests over REST, and review threads over GraphQL.
//!
//! GitHub keeps what a review is about in two places. The pull request, its
//! files, commits, reviews and conversation are REST. Code threads, with
//! their resolved and outdated state, are GraphQL only (REST review comments
//! carry neither), so threads are read and resolved there. A few things
//! GitHub does not hand over directly, and how this adapter gets them:
//!
//! - **The merge base** comes from the compare endpoint, since a pull request
//!   reports only the base branch's tip.
//! - **Blob ids** of a file's two sides come from the head blob GitHub names
//!   for each changed file and from directory listings at the base commit,
//!   so a file's identity is the same git blob id a local read would give.
//! - **Threads have no ETag**, so they are fetched each sync and compared by
//!   digest; everything else a sync reads is a conditional request.
//! - **A review's comments** are posted in one request, which is all or
//!   nothing; replies and file comments go first, one at a time, each with
//!   its id recorded as it lands (design §11.7).
//!
//! The adapter holds no token: the client asks for it on every request.

mod checks;
mod reading;
mod threads;
mod wire;
mod writing;

use std::fmt;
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
use lattice_core::domain::git_review::{
    ChangeRequestRef, CommitId, ForgeKind, ProjectPath, RepoPath,
};
use lattice_core::shared::error::{AppError, Result};

use crate::cache::ContentCache;
use crate::client::ApiClient;
use crate::images;

pub(crate) struct GithubForge {
    client: Arc<ApiClient>,
    cache: Arc<ContentCache>,
    /// Who the token belongs to, keyed by SHA-256 digest of the token it was
    /// fetched for so token rotation invalidates the cached identity.
    me: parking_lot::Mutex<Option<([u8; 32], ForgeUser)>>,
}

impl GithubForge {
    /// GitHub gives every link it has to show, so the adapter needs no web
    /// address of its own.
    pub(crate) fn new(client: Arc<ApiClient>, cache: Arc<ContentCache>) -> Self {
        Self {
            client,
            cache,
            me: parking_lot::Mutex::new(None),
        }
    }
}

impl fmt::Debug for GithubForge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GithubForge")
            .field("host", &self.client.host().as_str())
            .finish_non_exhaustive()
    }
}

/// `owner` and `repo` of a GitHub project, which has exactly those two.
pub(super) fn owner_and_repo(project: &ProjectPath) -> Result<(&str, &str)> {
    match project.as_str().split_once('/') {
        Some((owner, repo)) if !repo.contains('/') => Ok((owner, repo)),
        _ => Err(AppError::InvalidInput(format!(
            "{} isn't a GitHub project; GitHub projects are owner/repo",
            project.as_str()
        ))),
    }
}

#[async_trait]
impl ForgeReadPort for GithubForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    fn capabilities(&self) -> ForgeCapabilities {
        ForgeCapabilities {
            approve: true,
            request_changes: true,
            resolve_threads: true,
            multi_line: true,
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
        self.fetch_me().await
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
impl ForgeWritePort for GithubForge {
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
impl ForgeImagePort for GithubForge {
    async fn fetch_image(&self, url: &str, limit: u64) -> Result<RemoteImage> {
        images::fetch(&self.client, url, limit).await
    }
}
