//! A code host that lives in memory, and a service wired to it: what the
//! forge tests (`forge`, `forge_publish`) run the feature against.
//!
//! The host holds one change request, `github.com` project `o/r` number 128,
//! whose merge base has two files and whose head changes one of them and adds
//! another. It remembers every call it was asked, so a test can say what was
//! sent and, as importantly, what was not.

use super::support::Harness;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::ForgeHostDto;
use lattice_core::application::ports::credentials_port::CredentialsPort;
use lattice_core::application::ports::forge::{
    ChangeRequest, ChangeRequestQuery, ChangeRequestSummary, CrRevisions, FailedComment, Fetched,
    ForgeComment, ForgeHostSettings, ForgeImagePort, ForgeLocation, ForgePort, ForgeProject,
    ForgeReadPort, ForgeRegistryFactory, ForgeRegistryPort, ForgeThread, ForgeThreadId, ForgeUser,
    ForgeWritePort, Listing, OutgoingComment, OutgoingReview, OutgoingTarget, PostedComment,
    PublishProgress, RemoteImage, ReviewerStatus, SubmittedReview, TimelineItem, Validators,
};
use lattice_core::application::ports::git_repository::{
    ChangeSet, CommitSummary, FileChangeRecord, FileText, LineEnding, ReadLimits,
};
use lattice_core::domain::git_review::forge::{
    ChangeRequestState, ForgeCapabilities, ReviewerVerdict,
};
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{
    line_count, BlobId, BlobRef, ChangeRequestRef, ChangeStatus, CommitId, FileMode, ForgeHost,
    ForgeKind, ProjectPath, RepoPath, Side,
};
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The commit the request is compared from, and its head.
pub fn commit(number: u32) -> CommitId {
    CommitId::parse(&format!("{:040x}", 0xa000_0000_u64 + u64::from(number))).unwrap()
}

pub const BASE_A: &str = "one\ntwo\nthree\nfour\nfive\n";
pub const HEAD_A: &str = "one\ntwo\nTHREE\nfour\nfive\nsix\n";

pub fn path(text: &str) -> RepoPath {
    RepoPath::parse(text).unwrap()
}

pub fn cr_ref() -> ChangeRequestRef {
    ChangeRequestRef::new(
        ForgeHost::parse("github.com").unwrap(),
        ProjectPath::parse("o/r").unwrap(),
        128,
    )
    .unwrap()
}

pub fn person(login: &str) -> ForgeUser {
    ForgeUser {
        login: login.to_owned(),
        name: Some(login.to_uppercase()),
        avatar_url: Some(format!("https://avatars.example/{login}")),
        web_url: Some(format!("https://github.com/{login}")),
    }
}

/// A comment on the host.
pub fn said(id: &str, who: &str, body: &str, at: i64) -> ForgeComment {
    ForgeComment {
        id: id.to_owned(),
        author: person(who),
        body: body.to_owned(),
        suggestion: None,
        suggestion_span: None,
        created_at: at,
        updated_at: at,
        url: Some(format!("https://github.com/o/r/pull/128#c{id}")),
    }
}

/// A line of the head, as a thread's position names it.
pub fn on_head(line: u32) -> LinePoint {
    LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    }
}

/// A thread on one line of `src/a.rs` at the head.
pub fn thread_at(id: &str, line: u32, comments: Vec<ForgeComment>) -> ForgeThread {
    ForgeThread {
        id: ForgeThreadId::new(id),
        url: Some(format!("https://github.com/o/r/pull/128#t{id}")),
        position: DiffPosition {
            path: path("src/a.rs"),
            old_path: None,
            target: PositionTarget::Lines {
                start: on_head(line),
                end: on_head(line),
            },
        },
        commit: Some(commit(2)),
        resolved: false,
        outdated: false,
        comments,
    }
}

fn digest(value: &impl Hash) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn blob_of(text: &str) -> BlobId {
    BlobId::parse(&format!("{}{}", "0".repeat(24), digest(&text))).unwrap()
}

fn file_text(text: &str) -> FileText {
    FileText {
        id: blob_of(text),
        text: Some(text.to_owned()),
        binary: false,
        too_large: false,
        lossy: false,
        line_ending: LineEnding::Lf,
        line_count: line_count(text),
        size: text.len() as u64,
    }
}

type Files = BTreeMap<String, String>;

#[derive(Debug)]
struct State {
    capabilities: ForgeCapabilities,
    request: ChangeRequest,
    request_etag: u32,
    base: Files,
    head: Files,
    /// Other commits' files, for threads made on an earlier head.
    elsewhere: HashMap<(CommitId, String), String>,
    threads: Vec<ForgeThread>,
    threads_etag: u32,
    timeline: Vec<TimelineItem>,
    calls: Vec<String>,
    reads: usize,
    posted: Vec<OutgoingComment>,
    reviews: Vec<OutgoingReview>,
    /// Refuses `get` with this status and message.
    get_fails: Option<(u16, String)>,
    /// Refuses a comment with this status and message.
    comments_refused: Option<(u16, String)>,
    /// A review comment that fails the first time it is sent.
    fails_once: Option<String>,
    /// The summary of a review fails the first time it is sent with one.
    summary_fails_once: bool,
    next_id: u32,
}

#[derive(Debug)]
pub struct FakeForge {
    state: Mutex<State>,
}

impl FakeForge {
    pub fn new() -> Arc<Self> {
        let files = |list: &[(&str, &str)]| -> Files {
            list.iter()
                .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                .collect()
        };
        let cr = cr_ref();
        let request = ChangeRequest {
            summary: ChangeRequestSummary {
                cr: cr.clone(),
                title: "Add column strip".to_owned(),
                author: person("alice"),
                state: ChangeRequestState::Open,
                updated_at: 1_700_000_000_000,
                review_requested: true,
            },
            description_md: "Adds the strip.\n\n![shot](https://img.example/shot.png)".to_owned(),
            source_branch: "feat/review".to_owned(),
            target_branch: "main".to_owned(),
            revisions: CrRevisions {
                base: commit(1),
                start: commit(3),
                head: commit(2),
            },
            web_url: "https://github.com/o/r/pull/128".to_owned(),
            labels: vec!["ui".to_owned()],
            reviewers: vec![ReviewerStatus {
                user: person("bob"),
                verdict: ReviewerVerdict::Approved,
            }],
            checks: None,
            commits: 2,
            created_at: 1_699_000_000_000,
        };
        Arc::new(Self {
            state: Mutex::new(State {
                capabilities: ForgeCapabilities {
                    approve: true,
                    request_changes: true,
                    resolve_threads: true,
                    multi_line: true,
                    file_comments: true,
                    suggestions: true,
                    pending_reviews: true,
                    read_only: false,
                },
                request,
                request_etag: 1,
                base: files(&[("src/a.rs", BASE_A), ("src/b.rs", "b1\n")]),
                head: files(&[
                    ("src/a.rs", HEAD_A),
                    ("src/b.rs", "b1\n"),
                    ("src/c.rs", "new\n"),
                ]),
                elsewhere: HashMap::new(),
                threads: Vec::new(),
                threads_etag: 1,
                timeline: Vec::new(),
                calls: Vec::new(),
                reads: 0,
                posted: Vec::new(),
                reviews: Vec::new(),
                get_fails: None,
                comments_refused: None,
                fails_once: None,
                summary_fails_once: false,
                next_id: 0,
            }),
        })
    }

    /// The files at the merge base and at the head.
    pub fn set_files(&self, base: &[(&str, &str)], head: &[(&str, &str)]) {
        let files = |list: &[(&str, &str)]| -> Files {
            list.iter()
                .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
                .collect()
        };
        let mut state = self.state.lock();
        state.base = files(base);
        state.head = files(head);
    }

    /// The host takes comments again.
    pub fn allow_comments(&self) {
        self.state.lock().comments_refused = None;
    }

    /// The request's head becomes `head`, with these files.
    pub fn move_head(&self, head: CommitId, files: &[(&str, &str)]) {
        let mut state = self.state.lock();
        // The commit it was at stays readable, as a host keeps its history.
        let earlier = state.request.revisions.head.clone();
        let earlier_files: Vec<(String, String)> = state
            .head
            .iter()
            .map(|(path, text)| (path.clone(), text.clone()))
            .collect();
        for (path, text) in earlier_files {
            state.elsewhere.insert((earlier.clone(), path), text);
        }
        state.request.revisions.head = head;
        state.request.commits += 1;
        state.head = files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect();
        state.request_etag += 1;
    }

    /// The request's two commits become these (a clone that has them).
    pub fn set_commits(&self, base: CommitId, head: CommitId) {
        let mut state = self.state.lock();
        state.request.revisions.base = base;
        state.request.revisions.head = head;
        state.request_etag += 1;
    }

    pub fn set_threads(&self, threads: Vec<ForgeThread>) {
        let mut state = self.state.lock();
        state.threads = threads;
        state.threads_etag += 1;
    }

    /// A file as it was at an earlier commit.
    pub fn keep_file_at(&self, commit: CommitId, path: &str, text: &str) {
        self.state
            .lock()
            .elsewhere
            .insert((commit, path.to_owned()), text.to_owned());
    }

    pub fn set_capabilities(&self, capabilities: ForgeCapabilities) {
        self.state.lock().capabilities = capabilities;
    }

    pub fn set_timeline(&self, items: Vec<TimelineItem>) {
        self.state.lock().timeline = items;
    }

    pub fn fail_get(&self, status: u16, message: &str) {
        self.state.lock().get_fails = Some((status, message.to_owned()));
    }

    pub fn refuse_comments(&self, status: u16, message: &str) {
        self.state.lock().comments_refused = Some((status, message.to_owned()));
    }

    /// The review comment `local_id` fails the first time a review is sent.
    pub fn fail_once(&self, local_id: &str) {
        self.state.lock().fails_once = Some(local_id.to_owned());
    }

    /// The summary fails the first time a review is sent with one.
    pub fn fail_summary_once(&self) {
        self.state.lock().summary_fails_once = true;
    }

    pub fn called(&self, what: &str) -> usize {
        self.state
            .lock()
            .calls
            .iter()
            .filter(|call| call.as_str() == what)
            .count()
    }

    pub fn reads(&self) -> usize {
        self.state.lock().reads
    }

    pub fn posted(&self) -> Vec<OutgoingComment> {
        self.state.lock().posted.clone()
    }

    pub fn reviews(&self) -> Vec<OutgoingReview> {
        self.state.lock().reviews.clone()
    }

    pub fn threads_now(&self) -> Vec<ForgeThread> {
        self.state.lock().threads.clone()
    }

    fn note(state: &mut State, call: &str) {
        state.calls.push(call.to_owned());
    }

    fn next(state: &mut State, what: &str) -> String {
        state.next_id += 1;
        format!("{what}-{}", state.next_id)
    }

    /// What a comment of the person's looks like on the host once it is there.
    fn made(state: &mut State, comment: &OutgoingComment) -> ForgeComment {
        let id = Self::next(state, "posted");
        ForgeComment {
            id: id.clone(),
            author: person("me"),
            body: comment.body.clone(),
            suggestion: comment.suggestion.clone(),
            suggestion_span: None,
            created_at: 5_000,
            updated_at: 5_000,
            url: Some(format!("https://github.com/o/r/pull/128#c{id}")),
        }
    }

    /// Puts a comment on the host where it was asked to go; the thread it
    /// is in.
    fn place(state: &mut State, comment: &OutgoingComment, made: &ForgeComment) -> ForgeThreadId {
        match &comment.target {
            OutgoingTarget::Thread { position, head } => {
                let id = ForgeThreadId::new(Self::next(state, "T"));
                state.threads.push(ForgeThread {
                    id: id.clone(),
                    url: made.url.clone(),
                    position: position.clone(),
                    commit: Some(head.clone()),
                    resolved: false,
                    outdated: false,
                    comments: vec![made.clone()],
                });
                state.threads_etag += 1;
                id
            }
            OutgoingTarget::Reply { thread, .. } => {
                if let Some(held) = state.threads.iter_mut().find(|held| &held.id == thread) {
                    held.comments.push(made.clone());
                }
                state.threads_etag += 1;
                thread.clone()
            }
        }
    }
}

fn status_error(status: u16, message: &str) -> AppError {
    AppError::HttpStatus {
        status,
        message: message.to_owned(),
    }
}

#[async_trait]
impl ForgeReadPort for FakeForge {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    fn capabilities(&self) -> ForgeCapabilities {
        self.state.lock().capabilities
    }

    async fn whoami(&self) -> Result<ForgeUser> {
        Self::note(&mut self.state.lock(), "whoami");
        Ok(person("me"))
    }

    async fn list(
        &self,
        _project: &ForgeProject,
        _query: &ChangeRequestQuery,
    ) -> Result<Vec<ChangeRequestSummary>> {
        let mut state = self.state.lock();
        Self::note(&mut state, "list");
        Ok(vec![state.request.summary.clone()])
    }

    async fn get(
        &self,
        _cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<ChangeRequest>> {
        let mut state = self.state.lock();
        Self::note(&mut state, "get");
        if let Some((status, message)) = &state.get_fails {
            return Err(status_error(*status, message));
        }
        let etag = format!("etag-{}", state.request_etag);
        if seen.get("request") == Some(etag.as_str()) {
            return Ok(Fetched::NotModified);
        }
        Ok(Fetched::Fresh(
            state.request.clone(),
            Validators::new().with("request", etag),
        ))
    }

    async fn files(&self, _cr: &ChangeRequestRef, _revisions: &CrRevisions) -> Result<ChangeSet> {
        let mut state = self.state.lock();
        Self::note(&mut state, "files");
        let blob = |text: &String| BlobRef {
            id: blob_of(text),
            mode: FileMode::Regular,
            size: Some(text.len() as u64),
        };
        let mut files = Vec::new();
        for (name, head) in &state.head {
            let base = state.base.get(name);
            if base == Some(head) {
                continue;
            }
            files.push(FileChangeRecord {
                path: path(name),
                old_path: None,
                status: if base.is_some() {
                    ChangeStatus::Modified
                } else {
                    ChangeStatus::Added
                },
                old: base.map(blob),
                new: Some(blob(head)),
            });
        }
        for (name, base) in &state.base {
            if !state.head.contains_key(name) {
                files.push(FileChangeRecord {
                    path: path(name),
                    old_path: None,
                    status: ChangeStatus::Deleted,
                    old: Some(blob(base)),
                    new: None,
                });
            }
        }
        Ok(ChangeSet {
            files,
            truncated: false,
            untracked_truncated: false,
        })
    }

    async fn read(
        &self,
        _project: &ForgeProject,
        commit: &CommitId,
        file: &RepoPath,
        _limits: &ReadLimits,
    ) -> Result<FileText> {
        let mut state = self.state.lock();
        state.reads += 1;
        Self::note(&mut state, "read");
        let found = state
            .elsewhere
            .get(&(commit.clone(), file.as_str().to_owned()))
            .or_else(|| {
                if commit == &state.request.revisions.head {
                    state.head.get(file.as_str())
                } else if commit == &state.request.revisions.base {
                    state.base.get(file.as_str())
                } else {
                    None
                }
            });
        match found {
            Some(text) => Ok(file_text(text)),
            None => Err(status_error(404, "That file isn't there.")),
        }
    }

    async fn commits(&self, _cr: &ChangeRequestRef) -> Result<Listing<CommitSummary>> {
        Self::note(&mut self.state.lock(), "commits");
        Ok(Listing::complete(Vec::new()))
    }

    async fn threads(
        &self,
        _cr: &ChangeRequestRef,
        seen: &Validators,
    ) -> Result<Fetched<Listing<ForgeThread>>> {
        let mut state = self.state.lock();
        Self::note(&mut state, "threads");
        let etag = format!("etag-{}", state.threads_etag);
        if seen.get("threads") == Some(etag.as_str()) {
            return Ok(Fetched::NotModified);
        }
        Ok(Fetched::Fresh(
            Listing::complete(state.threads.clone()),
            Validators::new().with("threads", etag),
        ))
    }

    async fn timeline(&self, _cr: &ChangeRequestRef) -> Result<Listing<TimelineItem>> {
        let mut state = self.state.lock();
        Self::note(&mut state, "timeline");
        Ok(Listing::complete(state.timeline.clone()))
    }
}

#[async_trait]
impl ForgeWritePort for FakeForge {
    async fn comment_now(
        &self,
        _cr: &ChangeRequestRef,
        comment: &OutgoingComment,
    ) -> Result<PostedComment> {
        let mut state = self.state.lock();
        Self::note(&mut state, "comment_now");
        state.posted.push(comment.clone());
        if let Some((status, message)) = &state.comments_refused {
            return Err(status_error(*status, message));
        }
        if let OutgoingTarget::Thread { head, .. } = &comment.target {
            if head != &state.request.revisions.head {
                return Err(AppError::Conflict(
                    "New commits since this round. Refresh, then submit.".to_owned(),
                ));
            }
        }
        let made = Self::made(&mut state, comment);
        let thread = Self::place(&mut state, comment, &made);
        Ok(PostedComment {
            comment: made,
            resolve_error: None,
            thread: Some(thread),
        })
    }

    async fn reply_now(
        &self,
        _cr: &ChangeRequestRef,
        _thread: &ForgeThreadId,
        _body: &str,
    ) -> Result<PostedComment> {
        Self::note(&mut self.state.lock(), "reply_now");
        Err(AppError::InvalidState(
            "Replies go through comment_now in these tests.".to_owned(),
        ))
    }

    async fn post_timeline_comment(
        &self,
        _cr: &ChangeRequestRef,
        body: &str,
    ) -> Result<TimelineItem> {
        let mut state = self.state.lock();
        Self::note(&mut state, "post_timeline_comment");
        let id = Self::next(&mut state, "issue");
        let item = TimelineItem::Comment {
            id,
            author: person("me"),
            body_md: body.to_owned(),
            at: 6_000,
            url: None,
        };
        state.timeline.push(item.clone());
        Ok(item)
    }

    async fn submit_review(
        &self,
        _cr: &ChangeRequestRef,
        review: &OutgoingReview,
        progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview> {
        let mut state = self.state.lock();
        Self::note(&mut state, "submit_review");
        state.reviews.push(review.clone());
        if review.head != state.request.revisions.head {
            return Err(AppError::Conflict(
                "New commits since this round. Refresh, then submit.".to_owned(),
            ));
        }
        let mut failed = Vec::new();
        let mut landed: Vec<(OutgoingComment, ForgeComment)> = Vec::new();
        let mut published = 0u32;
        // A summary of its own, as a GitLab draft note is: when it is refused
        // the review is not sent, and the retry makes it again.
        let mut summary_error = None;
        if state.summary_fails_once && !review.body.is_empty() {
            state.summary_fails_once = false;
            summary_error = Some("The summary was refused.".to_owned());
        }
        for comment in &review.comments {
            if let Some(known) = &comment.forge_id {
                // Already on the host from an earlier try: it is not made again,
                // and it goes into the review with the rest.
                published += 1;
                let mut held = Self::made(&mut state, comment);
                held.id = known.clone();
                landed.push((comment.clone(), held));
                continue;
            }
            if state.fails_once.as_deref() == Some(comment.local_id.as_str()) {
                state.fails_once = None;
                progress.failed(&comment.local_id, "The line isn't in the diff.");
                failed.push(FailedComment {
                    local_id: comment.local_id.clone(),
                    error: "The line isn't in the diff.".to_owned(),
                });
                continue;
            }
            let made = Self::made(&mut state, comment);
            progress.landed(&comment.local_id, &made.id);
            published += 1;
            landed.push((comment.clone(), made));
        }
        if !failed.is_empty() || summary_error.is_some() {
            // Whatever landed is held with the review that wasn't sent: the
            // host's threads don't change.
            return Ok(SubmittedReview {
                published,
                failed,
                resolve_errors: Vec::new(),
                summary_error,
                verdict_applied: false,
                verdict_error: None,
                url: None,
            });
        }
        if !review.body.is_empty() {
            progress.summary_landed("summary-1");
        }
        for (comment, made) in &landed {
            Self::place(&mut state, comment, made);
        }
        Ok(SubmittedReview {
            published,
            failed,
            resolve_errors: Vec::new(),
            summary_error: None,
            verdict_applied: true,
            verdict_error: None,
            url: Some("https://github.com/o/r/pull/128#review-1".to_owned()),
        })
    }

    async fn set_resolved(
        &self,
        _cr: &ChangeRequestRef,
        thread: &ForgeThreadId,
        resolved: bool,
    ) -> Result<()> {
        let mut state = self.state.lock();
        Self::note(&mut state, "set_resolved");
        if let Some(held) = state.threads.iter_mut().find(|held| &held.id == thread) {
            held.resolved = resolved;
        }
        state.threads_etag += 1;
        Ok(())
    }
}

#[async_trait]
impl ForgeImagePort for FakeForge {
    async fn fetch_image(&self, url: &str, _limit: u64) -> Result<RemoteImage> {
        Self::note(&mut self.state.lock(), "fetch_image");
        if url.contains("avatars.example") || url.contains("img.example") {
            return Ok(RemoteImage {
                media_type: "image/png".to_owned(),
                bytes: vec![0x89, b'P', b'N', b'G'],
            });
        }
        Err(AppError::InvalidInput(
            "That image can't be loaded.".to_owned(),
        ))
    }
}

/// The hosts that are configured, and the one forge they all are.
struct FakeRegistry {
    hosts: Vec<ForgeHost>,
    forge: Arc<FakeForge>,
}

impl ForgeRegistryPort for FakeRegistry {
    fn resolve_url(&self, url: &str) -> Option<ForgeLocation> {
        // `https://HOST/OWNER/REPO/pull/N` and remotes `…HOST[:/]OWNER/REPO[.git]`.
        let text = url
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("ssh://")
            .trim_start_matches("git@");
        let (host, rest) = text.split_once(['/', ':'])?;
        let host = ForgeHost::parse(host).ok()?;
        if !self.hosts.contains(&host) {
            return None;
        }
        let mut parts = rest.trim_end_matches('/').split('/');
        let (owner, repo) = (parts.next()?, parts.next()?);
        let number = match (parts.next(), parts.next()) {
            (Some("pull"), Some(number)) => number.parse().ok(),
            _ => None,
        };
        Some(ForgeLocation {
            host,
            kind: ForgeKind::GitHub,
            project: ProjectPath::parse(&format!("{owner}/{repo}")).ok()?,
            number,
        })
    }

    fn forge(&self, host: &str) -> Option<Arc<dyn ForgePort>> {
        let host = ForgeHost::parse(host).ok()?;
        self.hosts
            .contains(&host)
            .then(|| Arc::clone(&self.forge) as Arc<dyn ForgePort>)
    }
}

struct FakeFactory {
    forge: Arc<FakeForge>,
}

impl ForgeRegistryFactory for FakeFactory {
    fn validate(&self, host: &ForgeHostSettings) -> Result<()> {
        if host.api_base.starts_with("https://") {
            Ok(())
        } else {
            Err(AppError::InvalidInput(
                "That API address can't be used.".to_owned(),
            ))
        }
    }

    fn build(&self, hosts: Vec<ForgeHostSettings>) -> Arc<dyn ForgeRegistryPort> {
        Arc::new(FakeRegistry {
            hosts: hosts.into_iter().map(|host| host.host).collect(),
            forge: Arc::clone(&self.forge),
        })
    }
}

/// A keychain in memory.
#[derive(Default)]
pub struct FakeKeychain {
    kept: Mutex<HashMap<String, String>>,
}

impl FakeKeychain {
    pub fn holds(&self, service: &str) -> bool {
        self.kept.lock().contains_key(service)
    }

    /// Everything kept, for a test that looks for a token where it must not
    /// be.
    pub fn secrets(&self) -> Vec<String> {
        self.kept.lock().values().cloned().collect()
    }
}

#[async_trait]
impl CredentialsPort for FakeKeychain {
    async fn set_api_key(&self, service: &str, key: &str) -> Result<()> {
        self.kept.lock().insert(service.to_owned(), key.to_owned());
        Ok(())
    }

    async fn get_api_key(&self, service: &str) -> Result<Option<String>> {
        Ok(self.kept.lock().get(service).cloned())
    }

    async fn delete_api_key(&self, service: &str) -> Result<()> {
        self.kept.lock().remove(service);
        Ok(())
    }

    async fn has_api_key(&self, service: &str) -> Result<bool> {
        Ok(self.kept.lock().contains_key(service))
    }

    async fn clear_all_credentials(&self) -> Result<()> {
        self.kept.lock().clear();
        Ok(())
    }

    async fn set_custom_endpoint(&self, _endpoint: &str) -> Result<()> {
        Ok(())
    }

    async fn get_custom_endpoint(&self) -> Result<Option<String>> {
        Ok(None)
    }
}

/// A token as a test pastes it.
pub const TOKEN: &str = "ghp_not_a_real_token_0123456789";

/// The review service of `Harness`, wired to a [`FakeForge`] and a keychain
/// in memory, with github.com added and its token saved.
pub struct ForgeHarness {
    pub h: Harness,
    pub forge: Arc<FakeForge>,
    pub keychain: Arc<FakeKeychain>,
}

impl ForgeHarness {
    pub async fn new() -> Self {
        let h = Harness::new().await;
        let forge = FakeForge::new();
        let keychain = Arc::new(FakeKeychain::default());
        h.service.set_forge(
            Arc::new(FakeFactory {
                forge: Arc::clone(&forge),
            }),
            Arc::clone(&keychain) as Arc<dyn CredentialsPort>,
        );
        let this = Self { h, forge, keychain };
        this.add_github().await;
        this
    }

    /// Adds github.com with a token, as the settings page does.
    pub async fn add_github(&self) -> ForgeHostDto {
        self.h
            .service
            .save_forge_host(
                "github.com",
                ForgeKind::GitHub,
                None,
                Vec::new(),
                Some(TOKEN.to_owned()),
                None,
            )
            .await
            .unwrap()
    }
}
