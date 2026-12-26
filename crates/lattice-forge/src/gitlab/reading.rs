//! Reading a merge request: the list, the request with its reviewers and
//! pipeline, its files, its commits, and one file's text.

use std::collections::{BTreeSet, HashMap};

use futures::stream::{self, StreamExt};
use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestQuery, ChangeRequestSummary, ChecksSummary, CrRevisions, Fetched,
    ForgeProject, ForgeUser, Listing, ReviewerStatus, Validators,
};
use lattice_core::application::ports::git_repository::{
    ChangeSet, CommitSummary, FileChangeRecord, FileText, ReadLimits,
};
use lattice_core::domain::git_review::forge::{ChecksState, ReviewerVerdict};
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeRequestRef, ChangeStatus, CommitId, FileMode, ForgeKind, RepoPath, Side,
};
use lattice_core::shared::error::{AppError, Result};

use super::wire::{
    author, state_of, Approvals, ChangesReply, CommitItem, DiffEntry, DiffRefs, Job, MergeRequest,
    Pipeline, TreeEntry, User,
};
use super::{GitlabForge, Me, DIGEST};
use crate::cache::ContentKey;
use crate::client::Pages;
use crate::common::{
    commit_id, digest_of, millis, parent_of, repo_path, reviewer_statuses, same_host, signature,
    subject_of, unusable, LIST_PAGES, LOOKUP_CONCURRENCY, PER_PAGE,
};
use crate::content::read_text;

/// A file's bytes as they are, not a JSON wrapper.
const RAW: &str = "application/octet-stream";

/// One directory's entries by file name.
type DirListing = HashMap<String, TreeEntry>;
/// The directories a change touches, by side and path.
type Directories = HashMap<(Side, String), DirListing>;

impl GitlabForge {
    /// Who the token belongs to: asked of GitLab, and remembered for the
    /// current token digest (a list filtered by who is asked, whether a
    /// request waits on this user).
    pub(super) async fn fetch_me(&self) -> Result<Me> {
        let before = self.client.token_digest().await?;
        let url = self.client.url(&["user"])?;
        let user: User = self.client.get_json(url).await?;
        let me = Me {
            id: user.id,
            user: user.into(),
        };
        let after = self.client.token_digest().await?;
        if let (Some(before), Some(after)) = (before, after) {
            if before == after {
                *self.me.lock() = Some((before, me.clone()));
            }
        }
        Ok(me)
    }

    /// The token's user for the current token, or asked now if uncached or
    /// after token rotation.
    pub(super) async fn me(&self) -> Result<Me> {
        if let Some(digest) = self.client.token_digest().await? {
            let cached = self
                .me
                .lock()
                .as_ref()
                .filter(|(cached_digest, _)| *cached_digest == digest)
                .map(|(_, me)| me.clone());
            if let Some(me) = cached {
                return Ok(me);
            }
        }
        self.fetch_me().await
    }

    // --- The list -------------------------------------------------------

    pub(super) async fn list_requests(
        &self,
        project: &ForgeProject,
        query: &ChangeRequestQuery,
    ) -> Result<Vec<ChangeRequestSummary>> {
        let me = self.me().await?;
        let me_id = me.id.to_string();
        let mut params: Vec<(&str, &str)> = vec![
            ("state", if query.open { "opened" } else { "all" }),
            ("order_by", "updated_at"),
            ("sort", "desc"),
            ("per_page", PER_PAGE),
        ];
        if query.mine {
            params.push(("author_id", me_id.as_str()));
        }
        if query.review_requested {
            params.push(("reviewer_id", me_id.as_str()));
        }
        let text = query
            .text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        if let Some(text) = text {
            params.push(("search", text));
        }
        let url = self.client.url_with(
            &["projects", project.path.as_str(), "merge_requests"],
            &params,
        )?;
        // External API rate-limit & picker latency guard: fetch up to `LIST_PAGES`
        // (200 most recently updated MRs); users narrow larger repos via server-side
        // `search`, `author_id`, and `reviewer_id` query parameters.
        let pages = self
            .client
            .get_pages::<MergeRequest>(url, LIST_PAGES)
            .await?;
        pages
            .items
            .iter()
            .map(|mr| -> Result<ChangeRequestSummary> {
                let cr = ChangeRequestRef::new(project.host.clone(), project.path.clone(), mr.iid)
                    .map_err(|_| unusable(ForgeKind::GitLab, "a merge request number"))?;
                Ok(summary_of(cr, mr, &me.user.login))
            })
            .collect()
    }

    // --- One request ----------------------------------------------------

    pub(super) async fn get_request(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<ChangeRequest>> {
        same_host(self.client.host(), cr)?;
        let project = cr.project.as_str();
        let number = cr.number.to_string();
        let url = self
            .client
            .url(&["projects", project, "merge_requests", &number])?;
        let mr: MergeRequest = self.client.get_json(url).await?;
        let me = self.me().await?;

        // Approvals decide only whether a reviewer shows as approved, so a
        // host that won't say leaves every reviewer as asked, not the whole
        // request unread.
        let approvers: Vec<User> = match self.read_approvals(project, &number).await {
            Ok(approvals) => approvals
                .approved_by
                .into_iter()
                .filter_map(|approver| approver.user)
                .collect(),
            Err(error) => {
                tracing::debug!(%error, "approvals could not be read");
                Vec::new()
            }
        };
        let commits = self.count_commits(cr).await?;
        let checks = match &mr.head_pipeline {
            Some(pipeline) => self.read_checks(project, pipeline).await,
            None => None,
        };

        let request = change_request_of(
            cr,
            mr,
            Around {
                me: &me.user.login,
                approvers,
                commits,
                checks,
                web_url: self.mr_url(cr),
            },
        )?;
        // GitLab's answers carry no ETag this adapter relies on, so a plain
        // request is always made and the mapped value is compared by digest.
        let digest = digest_of(&request);
        if seen.get(DIGEST) == Some(digest.as_str()) {
            return Ok(Fetched::NotModified);
        }
        Ok(Fetched::Fresh(
            request,
            Validators::new().with(DIGEST, digest),
        ))
    }

    /// Who has approved the merge request.
    pub(super) async fn read_approvals(&self, project: &str, number: &str) -> Result<Approvals> {
        let url = self
            .client
            .url(&["projects", project, "merge_requests", number, "approvals"])?;
        self.client.get_json(url).await
    }

    /// Where the head pipeline stands. Checks are optional: a pipeline whose
    /// jobs can't be read, or that has too many to count, still has its own
    /// status, and a status that is missing leaves no checks at all.
    async fn read_checks(&self, project: &str, pipeline: &Pipeline) -> Option<ChecksSummary> {
        let from_jobs = if pipeline.id == 0 {
            Counts::default()
        } else {
            match self.read_jobs(project, pipeline.id).await {
                Ok(jobs) if !jobs.more => counts_from_jobs(&jobs.items),
                Ok(_) => {
                    tracing::debug!("a pipeline has more jobs than can be counted");
                    Counts::default()
                }
                Err(error) => {
                    tracing::debug!(%error, "a pipeline's jobs could not be read");
                    Counts::default()
                }
            }
        };
        let counts = if from_jobs.is_empty() {
            counts_from_pipeline(&pipeline.status)
        } else {
            from_jobs
        };
        checks_of(counts, &pipeline.status, pipeline.web_url.clone())
    }

    async fn read_jobs(&self, project: &str, pipeline: u64) -> Result<Pages<Job>> {
        let id = pipeline.to_string();
        let url = self.client.url_with(
            &["projects", project, "pipelines", &id, "jobs"],
            &[("per_page", PER_PAGE)],
        )?;
        self.client.get_pages::<Job>(url, usize::MAX).await
    }

    // --- Files ----------------------------------------------------------

    pub(super) async fn list_files(
        &self,
        cr: &ChangeRequestRef,
        revisions: &CrRevisions,
    ) -> Result<ChangeSet> {
        same_host(self.client.host(), cr)?;
        let project = cr.project.as_str();
        let number = cr.number.to_string();
        let (entries, truncated) = self.diff_entries(project, &number).await?;

        // GitLab's diff names no blob ids, so each side's come from listing
        // the directories the changed files are in: the old paths at the
        // base commit, the new ones at the head.
        let mut wanted: BTreeSet<(Side, String)> = BTreeSet::new();
        for entry in &entries {
            let (new_name, old_name) = paths_of(entry);
            if !entry.new_file {
                wanted.insert((Side::Base, parent_of(old_name).to_owned()));
            }
            if !entry.deleted_file {
                wanted.insert((Side::Head, parent_of(new_name).to_owned()));
            }
        }
        let listings: Vec<((Side, String), Result<DirListing>)> = stream::iter(wanted)
            .map(move |(side, dir)| async move {
                let commit = match side {
                    Side::Base => &revisions.base,
                    Side::Head => &revisions.head,
                };
                let listing = self.list_directory(project, &dir, commit).await;
                ((side, dir), listing)
            })
            .buffer_unordered(LOOKUP_CONCURRENCY)
            .collect()
            .await;
        let mut directories: Directories = HashMap::new();
        for (key, listing) in listings {
            directories.insert(key, listing?);
        }

        let mut files = Vec::with_capacity(entries.len());
        for entry in &entries {
            files.push(
                self.record_of(entry, project, revisions, &directories)
                    .await?,
            );
        }
        Ok(ChangeSet {
            files,
            truncated,
            untracked_truncated: false,
        })
    }

    /// The merge request's changed files and whether GitLab's list ended
    /// before the request's files did. GitLab before 15.7 has no `/diffs`;
    /// its `/changes` is the same entries in one unpaginated answer.
    async fn diff_entries(&self, project: &str, number: &str) -> Result<(Vec<DiffEntry>, bool)> {
        let url = self.client.url_with(
            &["projects", project, "merge_requests", number, "diffs"],
            &[("per_page", PER_PAGE)],
        )?;
        match self.client.get_pages::<DiffEntry>(url, usize::MAX).await {
            Ok(pages) => Ok((pages.items, pages.more)),
            Err(AppError::HttpStatus { status: 404, .. }) => {
                let url =
                    self.client
                        .url(&["projects", project, "merge_requests", number, "changes"])?;
                let reply: ChangesReply = self.client.get_json(url).await?;
                Ok((reply.changes, reply.overflow))
            }
            Err(error) => Err(error),
        }
    }

    async fn record_of(
        &self,
        entry: &DiffEntry,
        project: &str,
        revisions: &CrRevisions,
        directories: &Directories,
    ) -> Result<FileChangeRecord> {
        let (new_name, old_name) = paths_of(entry);
        let path = repo_path(ForgeKind::GitLab, new_name)?;
        let before = repo_path(ForgeKind::GitLab, old_name)?;
        let old = if entry.new_file {
            None
        } else {
            let mode = mode_of(entry.a_mode.as_deref());
            Some(
                self.blob_at(
                    project,
                    &revisions.base,
                    Side::Base,
                    &before,
                    mode,
                    directories,
                )
                .await?,
            )
        };
        let new = if entry.deleted_file {
            None
        } else {
            let mode = mode_of(entry.b_mode.as_deref());
            Some(
                self.blob_at(
                    project,
                    &revisions.head,
                    Side::Head,
                    &path,
                    mode,
                    directories,
                )
                .await?,
            )
        };
        let status = status_of(
            entry,
            old.as_ref().map(|blob| blob.mode),
            new.as_ref().map(|blob| blob.mode),
        );
        Ok(FileChangeRecord {
            old_path: (before != path).then_some(before),
            path,
            status,
            old,
            new,
        })
    }

    /// One side of a changed file. The id comes from the file's directory
    /// listing at that side's commit. A directory of more entries than were
    /// read, or an entry the listing doesn't show, falls back to asking for
    /// the file itself. The mode is the diff's when it says one, else the
    /// listing's.
    async fn blob_at(
        &self,
        project: &str,
        commit: &CommitId,
        side: Side,
        path: &RepoPath,
        diff_mode: Option<FileMode>,
        directories: &Directories,
    ) -> Result<BlobRef> {
        let listed = directories
            .get(&(side, parent_of(path.as_str()).to_owned()))
            .and_then(|entries| entries.get(path.file_name()));
        let (id, listed_mode) = match listed {
            Some(entry) => (
                BlobId::parse(&entry.id).map_err(|_| unusable(ForgeKind::GitLab, "a file id"))?,
                tree_mode(entry),
            ),
            None => (self.blob_id_of(project, commit, path).await?, None),
        };
        Ok(BlobRef {
            id,
            mode: diff_mode.or(listed_mode).unwrap_or(FileMode::Regular),
            // A directory listing carries no sizes.
            size: None,
        })
    }

    /// A file's blob id at a commit, from the header GitLab sets on a `HEAD`
    /// request for it.
    async fn blob_id_of(
        &self,
        project: &str,
        commit: &CommitId,
        path: &RepoPath,
    ) -> Result<BlobId> {
        let url = self.client.url_with(
            &["projects", project, "repository", "files", path.as_str()],
            &[("ref", commit.as_str())],
        )?;
        let headers = match self.client.head(url).await {
            Ok(headers) => headers,
            Err(AppError::HttpStatus { status: 404, .. }) => {
                return Err(unusable(ForgeKind::GitLab, "a changed file's id"));
            }
            Err(error) => return Err(error),
        };
        headers
            .get("x-gitlab-blob-id")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| BlobId::parse(value).ok())
            .ok_or_else(|| unusable(ForgeKind::GitLab, "a changed file's id"))
    }

    /// The entries of one directory at a commit, by name. A directory that
    /// isn't there lists nothing. Sub-directories are left out: only files
    /// have blob ids a change can name.
    async fn list_directory(
        &self,
        project: &str,
        dir: &str,
        commit: &CommitId,
    ) -> Result<DirListing> {
        let mut query: Vec<(&str, &str)> = Vec::new();
        if !dir.is_empty() {
            query.push(("path", dir));
        }
        query.push(("ref", commit.as_str()));
        query.push(("per_page", PER_PAGE));
        let url = self
            .client
            .url_with(&["projects", project, "repository", "tree"], &query)?;
        match self.client.get_pages::<TreeEntry>(url, usize::MAX).await {
            Ok(pages) => Ok(pages
                .items
                .into_iter()
                .filter(|entry| entry.kind != "tree")
                .map(|entry| (entry.name.clone(), entry))
                .collect()),
            Err(AppError::HttpStatus { status: 404, .. }) => Ok(HashMap::new()),
            Err(error) => Err(error),
        }
    }

    // --- Commits and file text -----------------------------------------

    pub(super) async fn list_commits(
        &self,
        cr: &ChangeRequestRef,
    ) -> Result<Listing<CommitSummary>> {
        // GitLab lists a merge request's commits newest first, as a
        // repository does.
        let pages = self.fetch_commits(cr, usize::MAX).await?;
        let truncated = pages.more;
        let items = pages
            .items
            .into_iter()
            .map(commit_summary)
            .collect::<Result<Vec<_>>>()?;
        Ok(Listing { items, truncated })
    }

    /// How many commits the merge request has: GitLab's own `X-Total` header
    /// when it gives one, else the count across all pages.
    async fn count_commits(&self, cr: &ChangeRequestRef) -> Result<u32> {
        let pages = self.fetch_commits(cr, 1).await?;
        let counted = match pages.total {
            Some(total) => total,
            None if pages.more => {
                let all = self.fetch_commits(cr, usize::MAX).await?;
                u64::try_from(all.items.len()).unwrap_or(u64::MAX)
            }
            None => u64::try_from(pages.items.len()).unwrap_or(u64::MAX),
        };
        Ok(u32::try_from(counted).unwrap_or(u32::MAX))
    }

    async fn fetch_commits(
        &self,
        cr: &ChangeRequestRef,
        max_pages: usize,
    ) -> Result<Pages<CommitItem>> {
        same_host(self.client.host(), cr)?;
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &[
                "projects",
                cr.project.as_str(),
                "merge_requests",
                &number,
                "commits",
            ],
            &[("per_page", PER_PAGE)],
        )?;
        self.client.get_pages::<CommitItem>(url, max_pages).await
    }

    pub(super) async fn read_file(
        &self,
        project: &ForgeProject,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<FileText> {
        // The whole path is one segment: GitLab wants `a%2Fb%2Fc.rs`.
        let url = self.client.url_with(
            &[
                "projects",
                project.path.as_str(),
                "repository",
                "files",
                path.as_str(),
                "raw",
            ],
            &[("ref", commit.as_str())],
        )?;
        let key = ContentKey {
            host: project.host.as_str().to_owned(),
            project: project.path.key(),
            commit: commit.clone(),
            path: path.as_str().to_owned(),
        };
        read_text(&self.client, &self.cache, key, url, RAW, limits).await
    }
}

// --- Mapping, pure ---------------------------------------------------------

/// What a merge request's own endpoint doesn't hold.
pub(super) struct Around<'a> {
    /// The token's user name: whose review requests are the user's.
    pub me: &'a str,
    pub approvers: Vec<User>,
    pub commits: u32,
    pub checks: Option<ChecksSummary>,
    /// The merge request's address, for an answer that leaves it out.
    pub web_url: String,
}

pub(super) fn change_request_of(
    cr: &ChangeRequestRef,
    mr: MergeRequest,
    around: Around<'_>,
) -> Result<ChangeRequest> {
    let revisions = revisions_of(mr.diff_refs.as_ref())?;
    let summary = summary_of(cr.clone(), &mr, around.me);
    let reviewers = reviewers_of(&around.approvers, &mr.reviewers);
    Ok(ChangeRequest {
        summary,
        description_md: mr.description.unwrap_or_default(),
        source_branch: mr.source_branch,
        target_branch: mr.target_branch,
        revisions,
        web_url: mr.web_url.unwrap_or(around.web_url),
        labels: mr.labels,
        reviewers,
        checks: around.checks,
        commits: around.commits,
        created_at: millis(mr.created_at.as_deref()),
    })
}

fn summary_of(cr: ChangeRequestRef, mr: &MergeRequest, me: &str) -> ChangeRequestSummary {
    ChangeRequestSummary {
        cr,
        title: mr.title.clone(),
        author: author(mr.author.as_ref()),
        state: state_of(&mr.state, mr.is_draft()),
        updated_at: millis(mr.updated_at.as_deref()),
        review_requested: mr.reviewers.iter().any(|reviewer| reviewer.username == me),
    }
}

/// The commits a merge request is compared by. GitLab leaves `diff_refs` out
/// (or empty) while it prepares a new merge request.
pub(super) fn revisions_of(refs: Option<&DiffRefs>) -> Result<CrRevisions> {
    let preparing = || {
        AppError::Other(
            "GitLab is still preparing this merge request. Try again in a moment.".into(),
        )
    };
    let refs = refs.ok_or_else(preparing)?;
    if refs.base_sha.is_empty() || refs.start_sha.is_empty() || refs.head_sha.is_empty() {
        return Err(preparing());
    }
    Ok(CrRevisions {
        base: commit_id(ForgeKind::GitLab, &refs.base_sha)?,
        start: commit_id(ForgeKind::GitLab, &refs.start_sha)?,
        head: commit_id(ForgeKind::GitLab, &refs.head_sha)?,
    })
}

/// Each reviewer's standing: who approved, then who was asked and hasn't. A
/// reviewer who approved is not listed as asked again, and an approver who
/// was never asked still shows.
fn reviewers_of(approvers: &[User], requested: &[User]) -> Vec<ReviewerStatus> {
    let approved = approvers
        .iter()
        .map(|user| (ForgeUser::from(user), ReviewerVerdict::Approved));
    let waiting = requested
        .iter()
        .filter(|user| {
            !approvers
                .iter()
                .any(|approver| approver.username == user.username)
        })
        .map(ForgeUser::from);
    reviewer_statuses(approved, waiting)
}

fn commit_summary(item: CommitItem) -> Result<CommitSummary> {
    let message = item.message.as_deref().unwrap_or_default();
    let subject = match item.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => title.to_owned(),
        _ => subject_of(message),
    };
    Ok(CommitSummary {
        id: commit_id(ForgeKind::GitLab, &item.id)?,
        parents: item
            .parent_ids
            .iter()
            .map(|parent| commit_id(ForgeKind::GitLab, parent))
            .collect::<Result<Vec<_>>>()?,
        subject,
        author: signature(
            item.author_name.as_deref(),
            item.author_email.as_deref(),
            item.authored_date.as_deref(),
        ),
    })
}

// --- Checks ---------------------------------------------------------------

/// Checks counted by how they stand.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Counts {
    passed: u32,
    failed: u32,
    pending: u32,
}

enum Bucket {
    Passed,
    Failed,
    Pending,
}

impl Counts {
    fn is_empty(self) -> bool {
        self == Self::default()
    }

    fn add(&mut self, bucket: Bucket) {
        let count = match bucket {
            Bucket::Passed => &mut self.passed,
            Bucket::Failed => &mut self.failed,
            Bucket::Pending => &mut self.pending,
        };
        *count = count.saturating_add(1);
    }

    fn of_one(bucket: Bucket) -> Self {
        let mut counts = Self::default();
        counts.add(bucket);
        counts
    }
}

/// Jobs counted: success and skipped pass; failed and canceled fail; any
/// other job is still to run or running. A job that may fail without failing
/// its pipeline counts as passed when it failed, and isn't counted while it
/// waits to be started by hand: neither stops the pipeline, so neither
/// should read as a problem.
fn counts_from_jobs(jobs: &[Job]) -> Counts {
    let mut counts = Counts::default();
    for job in jobs {
        match (job.status.as_str(), job.allow_failure) {
            ("success" | "skipped", _) | ("failed", true) => counts.add(Bucket::Passed),
            ("failed" | "canceled", _) => counts.add(Bucket::Failed),
            ("manual", true) => {}
            _ => counts.add(Bucket::Pending),
        }
    }
    counts
}

/// A pipeline as one check, for when its jobs aren't known. A status GitLab
/// adds later is taken as still pending.
fn counts_from_pipeline(status: &str) -> Counts {
    match status {
        "" => Counts::default(),
        "success" | "skipped" => Counts::of_one(Bucket::Passed),
        "failed" | "canceled" | "canceling" => Counts::of_one(Bucket::Failed),
        _ => Counts::of_one(Bucket::Pending),
    }
}

/// A pipeline's checks: the counts, and a state that is failed whenever the
/// pipeline itself is failed or canceled, whatever its jobs count to (a job
/// that failed and was retried, or one that was allowed to fail, can leave
/// every counted job passed under a pipeline that is not).
fn checks_of(
    counts: Counts,
    pipeline_status: &str,
    web_url: Option<String>,
) -> Option<ChecksSummary> {
    let counted = ChecksState::of(counts.passed, counts.failed, counts.pending)?;
    let state = if matches!(pipeline_status, "failed" | "canceled" | "canceling") {
        ChecksState::Failed
    } else {
        counted
    };
    Some(ChecksSummary {
        state,
        passed: counts.passed,
        failed: counts.failed,
        pending: counts.pending,
        web_url,
    })
}

// --- Files ----------------------------------------------------------------

/// A changed file's new and old path. GitLab sends both for every entry (the
/// same when nothing was renamed); a missing one is taken from the other.
fn paths_of(entry: &DiffEntry) -> (&str, &str) {
    let new = if entry.new_path.is_empty() {
        &entry.old_path
    } else {
        &entry.new_path
    };
    let old = if entry.old_path.is_empty() {
        new
    } else {
        &entry.old_path
    };
    (new.as_str(), old.as_str())
}

/// A mode GitLab wrote as an octal string. `0` is how it says that side of
/// the file doesn't exist, and a mode git doesn't record in a tree is no
/// mode at all.
fn mode_of(raw: Option<&str>) -> Option<FileMode> {
    FileMode::parse_octal(raw?.trim()).ok()
}

/// A listing entry's mode: its own, or a submodule for a `commit` entry.
fn tree_mode(entry: &TreeEntry) -> Option<FileMode> {
    mode_of(entry.mode.as_deref())
        .or_else(|| (entry.kind == "commit").then_some(FileMode::Submodule))
}

/// How a file changed, from GitLab's flags and the mode on each side.
fn status_of(entry: &DiffEntry, old: Option<FileMode>, new: Option<FileMode>) -> ChangeStatus {
    if old == Some(FileMode::Submodule) || new == Some(FileMode::Submodule) {
        return ChangeStatus::Submodule;
    }
    if entry.new_file {
        ChangeStatus::Added
    } else if entry.deleted_file {
        ChangeStatus::Deleted
    } else if entry.renamed_file {
        ChangeStatus::Renamed {
            similarity: similarity_of(entry),
        }
    } else if became_other_kind(old, new) {
        ChangeStatus::TypeChanged
    } else {
        ChangeStatus::Modified
    }
}

/// A file that became a link or a link that became a file. A regular file
/// that became executable is the same kind of thing as far as its content
/// goes.
fn became_other_kind(old: Option<FileMode>, new: Option<FileMode>) -> bool {
    match (old, new) {
        (Some(was), Some(is)) => (was == FileMode::Symlink) != (is == FileMode::Symlink),
        _ => false,
    }
}

/// A forge reports no similarity for a rename. Git calls two files a rename
/// from 50% alike, so that is the least it can be, and a rename with nothing
/// to show in its diff is exactly alike. A diff GitLab left out for size
/// says nothing, so it is not taken for "nothing changed".
fn similarity_of(entry: &DiffEntry) -> u8 {
    if entry.diff.is_empty() && !entry.collapsed && !entry.too_large {
        100
    } else {
        50
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
