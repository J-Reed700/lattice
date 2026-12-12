//! A code host that lives in memory, and a service wired to it: what the
//! forge tests (`forge`) run the feature against.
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
    ChangeRequest, ChangeRequestQuery, ChangeRequestSummary, CrRevisions, Fetched, ForgeComment,
    ForgeHostSettings, ForgeLocation, ForgePort, ForgeProject, ForgeRegistryFactory,
    ForgeRegistryPort, ForgeThread, ForgeThreadId, ForgeUser, Listing, OutgoingComment,
    OutgoingReview, PostedComment, PublishProgress, RemoteImage, ReviewerStatus, SubmittedReview,
    TimelineItem, Validators,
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
    /// Refuses `get` with this status and message.
    get_fails: Option<(u16, String)>,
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
                get_fails: None,
            }),
        })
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

    fn note(state: &mut State, call: &str) {
        state.calls.push(call.to_owned());
    }
}

fn status_error(status: u16, message: &str) -> AppError {
    AppError::HttpStatus {
        status,
        message: message.to_owned(),
    }
}

/// What the host in memory answers to a write: reading a request is all these
/// tests ask of it, so a call that would change the host is a failure to see.
fn writes_refused() -> AppError {
    AppError::InvalidState("The host in memory takes no writes.".to_owned())
}

#[async_trait]
impl ForgePort for FakeForge {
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

    async fn comment_now(
        &self,
        _cr: &ChangeRequestRef,
        _comment: &OutgoingComment,
    ) -> Result<PostedComment> {
        Self::note(&mut self.state.lock(), "comment_now");
        Err(writes_refused())
    }

    async fn reply_now(
        &self,
        _cr: &ChangeRequestRef,
        _thread: &ForgeThreadId,
        _body: &str,
    ) -> Result<PostedComment> {
        Self::note(&mut self.state.lock(), "reply_now");
        Err(writes_refused())
    }

    async fn post_timeline_comment(
        &self,
        _cr: &ChangeRequestRef,
        _body: &str,
    ) -> Result<TimelineItem> {
        Self::note(&mut self.state.lock(), "post_timeline_comment");
        Err(writes_refused())
    }

    async fn submit_review(
        &self,
        _cr: &ChangeRequestRef,
        _review: &OutgoingReview,
        _progress: &dyn PublishProgress,
    ) -> Result<SubmittedReview> {
        Self::note(&mut self.state.lock(), "submit_review");
        Err(writes_refused())
    }

    async fn set_resolved(
        &self,
        _cr: &ChangeRequestRef,
        _thread: &ForgeThreadId,
        _resolved: bool,
    ) -> Result<()> {
        Self::note(&mut self.state.lock(), "set_resolved");
        Err(writes_refused())
    }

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
