//! Reading a pull request: the list, the request with its reviewers and
//! checks, its files, its commits, and one file's text.

use std::collections::{BTreeSet, HashMap, HashSet};

use futures::stream::{self, StreamExt};
use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestQuery, ChangeRequestSummary, CrRevisions, Fetched, ForgeProject,
    ForgeUser, Listing, ReviewerStatus, Validators,
};
use lattice_core::application::ports::git_repository::{
    ChangeSet, CommitSummary, FileChangeRecord, FileText, ReadLimits,
};
use lattice_core::domain::git_review::forge::ReviewerVerdict;
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeRequestRef, ChangeStatus, CommitId, FileMode, ForgeKind, RepoPath, Side,
};
use lattice_core::shared::error::{AppError, Result};
use reqwest::StatusCode;

use super::checks::Checks;
use super::wire::{
    self, author, state_of, CommitItem, Compare, ContentEntry, Contents, Pull, PullFile, Review,
    SearchItem, SearchResult,
};
use super::{owner_and_repo, GithubForge};
use crate::cache::ContentKey;
use crate::client::{with_page, Conditional, PAGES_BODY_LIMIT};
use crate::common::{
    commit_id, ghost, millis, repo_path, reviewer_statuses, same_host, signature, subject_of,
    unusable, web_address, LOOKUP_CONCURRENCY, PER_PAGE,
};
use crate::content::read_text;

/// GitHub's raw media type: a file's bytes, not a JSON wrapper.
const RAW: &str = "application/vnd.github.raw+json";
/// External protocol ceiling: GitHub's REST Search API (`/search/issues`)
/// serves at most 1,000 results (`10` pages at `per_page=100`) and rejects
/// requests past item 1,000 with HTTP 422.
const SEARCH_RESULT_LIMIT: usize = 1_000;
const SEARCH_MAX_PAGES: usize = 10;
/// External protocol ceiling: GitHub's `/pulls/{number}/files` REST endpoint
/// lists at most 3,000 files (`30` pages at `per_page=100`) on GitHub's servers.
const FILE_LIMIT: usize = 3_000;
const FILE_PAGES: usize = 30;
/// External protocol ceiling: GitHub's `/pulls/{number}/commits` REST endpoint
/// lists at most 250 commits on GitHub's servers without reporting truncation.
const COMMIT_LIMIT: usize = 250;
const COMMIT_PAGES: usize = 3;

/// A folder on one side of the change request.
type DirectoryKey = (Side, String);
/// A folder's entries, by name.
type DirectoryListing = HashMap<String, ContentEntry>;
/// Directory listings by side and directory, then by entry name.
type Directories = HashMap<DirectoryKey, DirectoryListing>;

const PULL: &str = "pull";
const HEAD: &str = "head";
const REVIEWS: &str = "reviews";
const CHECKS: &str = "checks";
const STATUS: &str = "status";

impl GithubForge {
    /// Who the token belongs to: asked of GitHub, and remembered for what
    /// needs it (whether a request waits on this user).
    pub(super) async fn fetch_me(&self) -> Result<ForgeUser> {
        let url = self.client.url(&["user"])?;
        let user: wire::User = self.client.get_json(url).await?;
        let me = ForgeUser::from(user);
        *self.me.lock() = Some(me.clone());
        Ok(me)
    }

    /// The token's user as last asked, or asked now if never.
    pub(super) async fn me(&self) -> Result<ForgeUser> {
        let known = self.me.lock().clone();
        match known {
            Some(me) => Ok(me),
            None => self.fetch_me().await,
        }
    }

    // --- The list -------------------------------------------------------

    pub(super) async fn list_requests(
        &self,
        project: &ForgeProject,
        query: &ChangeRequestQuery,
    ) -> Result<Vec<ChangeRequestSummary>> {
        let (owner, repo) = owner_and_repo(&project.path)?;
        let found = self.search_pulls(owner, repo, query, false).await?;
        // The list itself can't say which requests wait on the token's user
        // unless that was the question; a second search finds them.
        let requested: HashSet<u64> = if query.review_requested {
            found.iter().map(|item| item.number).collect()
        } else {
            self.search_pulls(owner, repo, query, true)
                .await?
                .iter()
                .map(|item| item.number)
                .collect()
        };
        found
            .into_iter()
            .map(|item| -> Result<ChangeRequestSummary> {
                let number = item.number;
                let merged = item
                    .pull_request
                    .as_ref()
                    .is_some_and(|pull| pull.merged_at.is_some());
                Ok(ChangeRequestSummary {
                    cr: ChangeRequestRef::new(project.host.clone(), project.path.clone(), number)
                        .map_err(|_| unusable(ForgeKind::GitHub, "a pull request number"))?,
                    title: item.title,
                    author: author(item.user),
                    state: state_of(&item.state, item.draft, merged),
                    updated_at: millis(Some(&item.updated_at)),
                    review_requested: requested.contains(&number),
                })
            })
            .collect()
    }

    async fn search_pulls(
        &self,
        owner: &str,
        repo: &str,
        query: &ChangeRequestQuery,
        requested_from_me: bool,
    ) -> Result<Vec<SearchItem>> {
        let mut terms = vec![format!("repo:{owner}/{repo}"), "is:pr".to_owned()];
        if query.open {
            terms.push("is:open".to_owned());
        }
        if query.mine {
            terms.push("author:@me".to_owned());
        }
        if query.review_requested || requested_from_me {
            terms.push("review-requested:@me".to_owned());
        }
        if let Some(text) = query
            .text
            .as_deref()
            .map(plain_words)
            .filter(|text| !text.is_empty())
        {
            terms.push(text);
        }
        let q = terms.join(" ");
        let url = self.client.url_with(
            &["search", "issues"],
            &[
                ("q", q.as_str()),
                ("sort", "updated"),
                ("order", "desc"),
                ("per_page", PER_PAGE),
            ],
        )?;
        let page = self
            .client
            .get_json_page::<SearchResult>(url.clone())
            .await?;
        let mut items = page.value.items;
        let mut next = page.next;
        let mut fetched = 1usize;
        let mut read = page.size;
        let mut seen_pages = std::collections::HashSet::from([1u32]);
        while let Some(next_page) = next {
            if !seen_pages.insert(next_page)
                || fetched >= SEARCH_MAX_PAGES
                || items.len() >= SEARCH_RESULT_LIMIT
                || read >= PAGES_BODY_LIMIT
            {
                break;
            }
            let more = self
                .client
                .get_json_page::<SearchResult>(with_page(&url, next_page))
                .await?;
            if more.value.items.is_empty() {
                break;
            }
            items.extend(more.value.items);
            read = read.saturating_add(more.size);
            fetched += 1;
            next = more.next;
        }
        if items.len() > SEARCH_RESULT_LIMIT {
            items.truncate(SEARCH_RESULT_LIMIT);
        }
        Ok(items)
    }

    // --- One request ----------------------------------------------------

    pub(super) async fn get_request(
        &self,
        cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<ChangeRequest>> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let pull_url = self.client.url(&["repos", owner, repo, "pulls", &number])?;
        let reviews_url = self.client.url_with(
            &["repos", owner, repo, "pulls", &number, "reviews"],
            &[("per_page", PER_PAGE)],
        )?;

        // Ask each endpoint whether it changed. A pull request's checks are
        // for its head commit, which only an earlier answer can name when the
        // request itself hasn't changed, so the head is kept beside the ETags.
        let known_head = seen
            .get(HEAD)
            .and_then(|head| commit_id(ForgeKind::GitHub, head).ok());
        let pull_seen = known_head.as_ref().and(seen.get(PULL));
        let pull_probe = self
            .client
            .get_json_etag::<Pull>(pull_url.clone(), pull_seen)
            .await?;
        let reviews_probe = self
            .client
            .get_pages_etag::<Review>(reviews_url.clone(), seen.get(REVIEWS), usize::MAX)
            .await?;
        let head = match (&pull_probe, &known_head) {
            (Conditional::Modified { value, .. }, _) => {
                Some(commit_id(ForgeKind::GitHub, &value.head.sha)?)
            }
            (Conditional::NotModified, head) => head.clone(),
        };
        let checks_probe = match &head {
            Some(head) => {
                self.read_checks(owner, repo, head, seen.get(CHECKS), seen.get(STATUS))
                    .await
            }
            None => Checks::Unchanged,
        };

        let unchanged = matches!(pull_probe, Conditional::NotModified)
            && matches!(reviews_probe, Conditional::NotModified)
            && matches!(checks_probe, Checks::Unchanged);
        if unchanged {
            return Ok(Fetched::NotModified);
        }

        // Something changed. What answered 304 is asked for again, whole.
        let (pull, pull_etag) = match pull_probe {
            Conditional::Modified { value, etag } => (value, etag),
            Conditional::NotModified => {
                match self.client.get_json_etag::<Pull>(pull_url, None).await? {
                    Conditional::Modified { value, etag } => (value, etag),
                    Conditional::NotModified => return Err(not_modified_unasked()),
                }
            }
        };
        let (reviews, reviews_etag) = match reviews_probe {
            Conditional::Modified { value, etag } => (value.items, etag),
            Conditional::NotModified => match self
                .client
                .get_pages_etag::<Review>(reviews_url, None, usize::MAX)
                .await?
            {
                Conditional::Modified { value, etag } => (value.items, etag),
                Conditional::NotModified => return Err(not_modified_unasked()),
            },
        };
        let head = commit_id(ForgeKind::GitHub, &pull.head.sha)?;
        let (checks, runs_etag, status_etag) = match checks_probe {
            Checks::Read {
                summary,
                runs_etag,
                status_etag,
            } => (summary, runs_etag, status_etag),
            // The checks were as they were, but the pull request or its
            // reviews changed: they are read again for the summary.
            Checks::Unchanged => match self.read_checks(owner, repo, &head, None, None).await {
                Checks::Read {
                    summary,
                    runs_etag,
                    status_etag,
                } => (summary, runs_etag, status_etag),
                Checks::Unchanged => (None, None, None),
            },
        };

        let start = commit_id(ForgeKind::GitHub, &pull.base.sha)?;
        let merge_base = self.merge_base(owner, repo, &start, &head).await?;
        let me = self.me().await?.login;
        let review_requested = pull.requested_reviewers.iter().any(|user| user.login == me);

        let mut validators = Validators::new().with(HEAD, head.as_str());
        for (name, etag) in [
            (PULL, pull_etag),
            (REVIEWS, reviews_etag),
            (CHECKS, runs_etag),
            (STATUS, status_etag),
        ] {
            if let Some(etag) = etag {
                validators = validators.with(name, etag);
            }
        }

        let summary = ChangeRequestSummary {
            cr: cr.clone(),
            title: pull.title.clone(),
            author: author(pull.user.clone()),
            state: state_of(
                &pull.state,
                pull.draft,
                pull.merged || pull.merged_at.is_some(),
            ),
            updated_at: millis(Some(&pull.updated_at)),
            review_requested,
        };
        let reviewers = reviewers_of(&reviews, &pull);
        // The address is a link on the page: GitHub's own unless it sent
        // something no link may open.
        let web_url = web_address(&pull.html_url)
            .unwrap_or_else(|| format!("https://{}/{}/pull/{}", cr.host, cr.project, cr.number));
        let request = ChangeRequest {
            summary,
            description_md: pull.body.clone().unwrap_or_default(),
            source_branch: pull.head.name.clone(),
            target_branch: pull.base.name.clone(),
            revisions: CrRevisions {
                base: merge_base,
                start,
                head,
            },
            web_url: web_url.clone(),
            labels: pull.labels.iter().map(|label| label.name.clone()).collect(),
            reviewers,
            checks: checks.map(|mut checks| {
                checks.web_url = Some(format!("{web_url}/checks"));
                checks
            }),
            commits: pull.commits,
            created_at: millis(Some(&pull.created_at)),
        };
        Ok(Fetched::Fresh(request, validators))
    }

    /// The commit the pull request's head and its base branch's tip last had
    /// in common.
    async fn merge_base(
        &self,
        owner: &str,
        repo: &str,
        start: &CommitId,
        head: &CommitId,
    ) -> Result<CommitId> {
        let range = format!("{start}...{head}");
        let url = self.client.url_with(
            &["repos", owner, repo, "compare", &range],
            &[("per_page", "1")],
        )?;
        let compare: Compare = self.client.get_json(url).await?;
        commit_id(ForgeKind::GitHub, &compare.merge_base_commit.sha)
    }

    // --- Files ----------------------------------------------------------

    pub(super) async fn list_files(
        &self,
        cr: &ChangeRequestRef,
        revisions: &CrRevisions,
    ) -> Result<ChangeSet> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &["repos", owner, repo, "pulls", &number, "files"],
            &[("per_page", PER_PAGE)],
        )?;
        let pages = self.client.get_pages::<PullFile>(url, FILE_PAGES).await?;
        let truncated = pages.more || pages.items.len() >= FILE_LIMIT;
        let files = pages.items;

        // GitHub names the head blob of each changed file, but not its mode
        // and not the base blob. Both come from listing the directories the
        // files were in: the old paths at the base commit, the new ones at
        // the head (a symlink and a submodule are only told apart there).
        let mut wanted: BTreeSet<(Side, String)> = BTreeSet::new();
        for file in &files {
            if file.status != "added" {
                wanted.insert((Side::Base, parent_of(base_path_of(file)).to_owned()));
            }
            if file.status != "removed" {
                wanted.insert((Side::Head, parent_of(&file.filename).to_owned()));
            }
        }
        let listings: Vec<(DirectoryKey, Result<DirectoryListing>)> = stream::iter(wanted)
            .map(|(side, dir)| async move {
                let commit = match side {
                    Side::Base => &revisions.base,
                    Side::Head => &revisions.head,
                };
                let listing = self.list_directory(owner, repo, &dir, commit).await;
                ((side, dir), listing)
            })
            .buffer_unordered(LOOKUP_CONCURRENCY)
            .collect()
            .await;
        let mut directories: Directories = HashMap::new();
        for (key, listing) in listings {
            directories.insert(key, listing?);
        }

        let mut records = Vec::with_capacity(files.len());
        for file in &files {
            if file.status == "unchanged" {
                continue;
            }
            records.push(
                self.record_of(file, owner, repo, revisions, &directories)
                    .await?,
            );
        }
        Ok(ChangeSet {
            files: records,
            truncated,
            untracked_truncated: false,
        })
    }

    async fn record_of(
        &self,
        file: &PullFile,
        owner: &str,
        repo: &str,
        revisions: &CrRevisions,
        directories: &Directories,
    ) -> Result<FileChangeRecord> {
        let path = repo_path(ForgeKind::GitHub, &file.filename)?;
        let old_path = file
            .previous_filename
            .as_deref()
            .map(|previous| repo_path(ForgeKind::GitHub, previous))
            .transpose()?;

        let old_entry = if file.status == "added" {
            None
        } else {
            let old = old_path.as_ref().unwrap_or(&path);
            Some(
                self.entry_at(owner, repo, &revisions.base, Side::Base, old, directories)
                    .await?,
            )
        };
        let new_entry = if file.status == "removed" {
            None
        } else {
            Some(
                self.entry_at(owner, repo, &revisions.head, Side::Head, &path, directories)
                    .await?,
            )
        };
        let old = old_entry.as_ref().map(blob_ref).transpose()?;
        let new = match (&new_entry, file.sha.as_deref()) {
            (None, _) => None,
            // The pull request's own list is the authority on the head blob;
            // the directory gives its mode.
            (Some(entry), Some(sha)) => Some(BlobRef {
                id: BlobId::parse(sha).map_err(|_| unusable(ForgeKind::GitHub, "a file id"))?,
                mode: mode_of(entry),
                size: entry.size,
            }),
            (Some(entry), None) => Some(blob_ref(entry)?),
        };
        let status = status_of(
            &file.status,
            file.changes,
            old.as_ref().map(|blob| blob.mode),
            new.as_ref().map(|blob| blob.mode),
        );
        Ok(FileChangeRecord {
            path,
            old_path,
            status,
            old,
            new,
        })
    }

    /// A file's entry at a commit: from its directory's listing, or, when the
    /// listing doesn't hold it (a directory of more than 1,000 files is cut
    /// short), from asking for the file itself.
    async fn entry_at(
        &self,
        owner: &str,
        repo: &str,
        commit: &CommitId,
        side: Side,
        path: &RepoPath,
        directories: &Directories,
    ) -> Result<ContentEntry> {
        let listed = directories
            .get(&(side, parent_of(path.as_str()).to_owned()))
            .and_then(|entries| entries.get(path.file_name()));
        if let Some(entry) = listed {
            return Ok(entry.clone());
        }
        let mut segments = vec!["repos", owner, repo, "contents"];
        segments.extend(path.segments());
        let url = self
            .client
            .url_with(&segments, &[("ref", commit.as_str())])?;
        match self.client.get_json::<Contents>(url).await? {
            Contents::File(entry) => Ok(entry),
            Contents::Directory(_) => {
                Err(unusable(ForgeKind::GitHub, "a directory where a file was"))
            }
        }
    }

    /// The entries of one directory at a commit, by name. A directory that
    /// isn't there lists nothing.
    async fn list_directory(
        &self,
        owner: &str,
        repo: &str,
        dir: &str,
        commit: &CommitId,
    ) -> Result<HashMap<String, ContentEntry>> {
        let mut segments = vec!["repos", owner, repo, "contents"];
        segments.extend(dir.split('/').filter(|segment| !segment.is_empty()));
        let url = self
            .client
            .url_with(&segments, &[("ref", commit.as_str())])?;
        match self.client.get_json::<Contents>(url).await {
            Ok(Contents::Directory(entries)) => Ok(entries
                .into_iter()
                .map(|entry| (entry.name.clone(), entry))
                .collect()),
            Ok(Contents::File(_)) => Ok(HashMap::new()),
            Err(AppError::HttpStatus { status, .. })
                if status == StatusCode::NOT_FOUND.as_u16() =>
            {
                Ok(HashMap::new())
            }
            Err(error) => Err(error),
        }
    }

    // --- Commits and file text -----------------------------------------

    pub(super) async fn list_commits(
        &self,
        cr: &ChangeRequestRef,
    ) -> Result<Listing<CommitSummary>> {
        same_host(self.client.host(), cr)?;
        let (owner, repo) = owner_and_repo(&cr.project)?;
        let number = cr.number.to_string();
        let url = self.client.url_with(
            &["repos", owner, repo, "pulls", &number, "commits"],
            &[("per_page", PER_PAGE)],
        )?;
        let pages = self
            .client
            .get_pages::<CommitItem>(url, COMMIT_PAGES)
            .await?;
        // GitHub stops at 250 commits and doesn't say it has.
        let truncated = pages.more || pages.items.len() >= COMMIT_LIMIT;
        let mut commits = pages
            .items
            .into_iter()
            .map(commit_summary)
            .collect::<Result<Vec<_>>>()?;
        // GitHub lists oldest first; a repository lists newest first.
        commits.reverse();
        Ok(Listing {
            items: commits,
            truncated,
        })
    }

    pub(super) async fn read_file(
        &self,
        project: &ForgeProject,
        commit: &CommitId,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<FileText> {
        let (owner, repo) = owner_and_repo(&project.path)?;
        let mut segments = vec!["repos", owner, repo, "contents"];
        segments.extend(path.segments());
        let url = self
            .client
            .url_with(&segments, &[("ref", commit.as_str())])?;
        let key = ContentKey {
            host: project.host.as_str().to_owned(),
            project: project.path.key(),
            commit: commit.clone(),
            path: path.as_str().to_owned(),
        };
        read_text(&self.client, &self.cache, key, url, RAW, limits).await
    }
}

fn not_modified_unasked() -> AppError {
    AppError::InternalError(
        "GitHub answered 'not modified' to a request that asked nothing of the kind".into(),
    )
}

/// The directory a path is in; empty at the top.
fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// The path a changed file had at the base: its old name if it was renamed.
fn base_path_of(file: &PullFile) -> &str {
    file.previous_filename.as_deref().unwrap_or(&file.filename)
}

/// What a listing says a file is. GitHub's contents API tells a symlink and
/// a submodule from a file, but not whether a file is executable, so a file
/// is `Regular`.
fn mode_of(entry: &ContentEntry) -> FileMode {
    match entry.kind.as_str() {
        "symlink" => FileMode::Symlink,
        "submodule" => FileMode::Submodule,
        _ => FileMode::Regular,
    }
}

fn blob_ref(entry: &ContentEntry) -> Result<BlobRef> {
    Ok(BlobRef {
        id: BlobId::parse(&entry.sha).map_err(|_| unusable(ForgeKind::GitHub, "a file id"))?,
        mode: mode_of(entry),
        size: entry.size,
    })
}

/// How a path changed. A submodule on either side makes it a submodule
/// change, and a file that became a symlink (or back) is a type change,
/// whatever GitHub calls it. A forge reports no similarity for a rename; git
/// calls two files a rename from 50% alike, so that is the least it can be,
/// and an untouched file is exactly alike.
fn status_of(
    status: &str,
    changes: u32,
    old: Option<FileMode>,
    new: Option<FileMode>,
) -> ChangeStatus {
    if old == Some(FileMode::Submodule) || new == Some(FileMode::Submodule) {
        return ChangeStatus::Submodule;
    }
    let similarity = if changes == 0 { 100 } else { 50 };
    match status {
        "added" => ChangeStatus::Added,
        "removed" => ChangeStatus::Deleted,
        "renamed" => ChangeStatus::Renamed { similarity },
        "copied" => ChangeStatus::Copied { similarity },
        _ => match (old, new) {
            (Some(before), Some(after)) if before != after => ChangeStatus::TypeChanged,
            _ => ChangeStatus::Modified,
        },
    }
}

fn commit_summary(item: CommitItem) -> Result<CommitSummary> {
    let author = item.commit.author;
    Ok(CommitSummary {
        id: commit_id(ForgeKind::GitHub, &item.sha)?,
        parents: item
            .parents
            .iter()
            .map(|parent| commit_id(ForgeKind::GitHub, &parent.sha))
            .collect::<Result<Vec<_>>>()?,
        subject: subject_of(&item.commit.message),
        author: signature(
            author.as_ref().and_then(|a| a.name.as_deref()),
            author.as_ref().and_then(|a| a.email.as_deref()),
            author.as_ref().and_then(|a| a.date.as_deref()),
        ),
    })
}

/// Each reviewer's standing from the reviews given and the reviews asked for.
/// The pull request's author is no reviewer of it: their own comments on it
/// (GitHub files each as a "commented" review) don't list them.
fn reviewers_of(reviews: &[Review], pull: &Pull) -> Vec<ReviewerStatus> {
    let writer = pull.user.as_ref().map(|user| user.login.as_str());
    let given = reviews.iter().filter_map(|review| {
        let verdict = wire::verdict_of(&review.state)?;
        let reviewer = review.user.as_ref().map(|user| user.login.as_str());
        if verdict == ReviewerVerdict::Commented && reviewer.is_some() && reviewer == writer {
            return None;
        }
        let user = review.user.clone().map_or_else(ghost, ForgeUser::from);
        Some((user, verdict))
    });
    let requested = pull
        .requested_reviewers
        .iter()
        .cloned()
        .map(ForgeUser::from);
    reviewer_statuses(given, requested)
}

/// A search text with anything that could be a qualifier (`repo:other/x`)
/// taken out, so a query can't search somewhere else.
fn plain_words(text: &str) -> String {
    text.split_whitespace()
        .filter(|word| !word.contains(':'))
        .map(|word| word.trim_matches('"'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
