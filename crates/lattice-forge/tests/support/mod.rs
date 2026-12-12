//! What the behavioural suite shares: a registry wired to a local mock
//! server, the facts both forges' fixtures agree on, and the question "what
//! was sent" asked the same way of either.
//!
//! The suite is one set of scenarios run against both adapters. Each forge
//! has a module (`github`, `gitlab`) of functions with the same names that
//! mount that forge's recorded responses on the mock server; `Rig` forwards to
//! the right one. The fixtures are JSON under `tests/fixtures/<forge>/`,
//! written from the forges' documented response shapes. Both describe the same
//! change request, so what the adapters make of them can be compared.

#![allow(dead_code)]

pub mod github;
pub mod gitlab;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use lattice_core::application::ports::forge::{
    ForgePort, ForgeProject, ForgeRegistryPort, ForgeThreadId, OutgoingComment, OutgoingReview,
    OutgoingTarget, PublishProgress,
};
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{
    ChangeRequestRef, CommitId, ForgeHost, ForgeKind, ProjectPath, RepoPath, Side,
};
use lattice_core::shared::error::Result;
use lattice_forge::{ForgeHostConfig, ForgeRegistry, ForgeRegistryBuilder, Pacing, TokenSource};
use serde_json::Value;
use wiremock::MockServer;

/// The token the fixtures expect, and that no output may ever hold.
pub const TOKEN: &str = "test-token-123";

pub const MERGE_BASE: &str = "1111111111111111111111111111111111111111";
pub const START: &str = "2222222222222222222222222222222222222222";
pub const HEAD: &str = "3333333333333333333333333333333333333333";
pub const OLD_HEAD: &str = "4444444444444444444444444444444444444444";

/// The caller's name for one submission: the same across its retries.
pub const SUBMISSION: &str = "submission-1";

pub fn commit(sha: &str) -> CommitId {
    CommitId::parse(sha).unwrap()
}

pub fn path(value: &str) -> RepoPath {
    RepoPath::parse(value).unwrap()
}

/// Which forge a scenario runs against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    GitHub,
    GitLab,
}

/// What goes wrong, once, in a publishing scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flaky {
    /// Nothing.
    Never,
    /// The reply, "Reply one", is refused with a 500 the first time it is
    /// sent (on GitLab, its draft note is).
    ReplyOnce,
    /// GitLab only: the summary's draft note, "Overall: good.", is refused
    /// with a 500 the first time it is sent.
    SummaryOnce,
}

/// A token source that holds one token.
pub struct Tokens(Mutex<Option<String>>);

impl Tokens {
    pub fn new(token: Option<&str>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(token.map(str::to_owned))))
    }
}

#[async_trait]
impl TokenSource for Tokens {
    async fn token(&self, _host: &ForgeHost) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().clone())
    }
}

/// Everything one scenario needs: a mock server standing in for the forge,
/// and the registry, adapter and change request pointed at it.
pub struct Rig {
    pub which: Which,
    pub server: MockServer,
    pub registry: ForgeRegistry,
    pub forge: Arc<dyn ForgePort>,
    pub cr: ChangeRequestRef,
    pub project: ForgeProject,
    _cache: tempfile::TempDir,
}

impl Rig {
    pub async fn new(which: Which) -> Self {
        Self::build(which, Some(TOKEN), fast(), false).await
    }

    pub async fn with(which: Which, token: Option<&str>, pacing: Pacing) -> Self {
        Self::build(which, token, pacing, false).await
    }

    /// A host the user has made read-only.
    pub async fn read_only(which: Which) -> Self {
        Self::build(which, Some(TOKEN), fast(), true).await
    }

    async fn build(which: Which, token: Option<&str>, pacing: Pacing, read_only: bool) -> Self {
        let server = MockServer::start().await;
        let (host_name, kind, api_base, project_path) = match which {
            Which::GitHub => (
                "github.test",
                ForgeKind::GitHub,
                server.uri(),
                "acme/widgets",
            ),
            Which::GitLab => (
                "gitlab.test",
                ForgeKind::GitLab,
                format!("{}/api/v4", server.uri()),
                "acme/team/widgets",
            ),
        };
        let host = ForgeHost::parse(host_name).unwrap();
        let cache = tempfile::tempdir().unwrap();
        // The mock forge is on this machine, and serves its pictures from here.
        let registry = ForgeRegistryBuilder::with_pacing(
            Tokens::new(token),
            cache.path().join("forge-cache"),
            pacing,
        )
        .serving_pictures_from_this_machine()
        .build(vec![ForgeHostConfig {
            host: host.clone(),
            kind,
            api_base,
            web_base: format!("https://{host_name}"),
            aliases: vec![],
            read_only,
        }]);
        let forge = registry
            .forge(host_name)
            .expect("the host is configured and its address is usable");
        let project_path = ProjectPath::parse(project_path).unwrap();
        let cr = ChangeRequestRef::new(host.clone(), project_path.clone(), 12).unwrap();
        let project = ForgeProject {
            host,
            kind,
            path: project_path,
            web_url: format!("https://{host_name}/{}", cr.project),
        };
        Self {
            which,
            server,
            registry,
            forge,
            cr,
            project,
            _cache: cache,
        }
    }

    /// The path of the current-user endpoint on this forge's mock server.
    pub fn user_path(&self) -> &'static str {
        match self.which {
            Which::GitHub => "/user",
            Which::GitLab => "/api/v4/user",
        }
    }

    // --- What was sent -------------------------------------------------

    /// Every request the mock server has seen, as (method, path, body).
    pub async fn sent(&self) -> Vec<(String, String, String)> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .map(|request| {
                (
                    request.method.to_string(),
                    request.url.path().to_owned(),
                    String::from_utf8_lossy(&request.body).into_owned(),
                )
            })
            .collect()
    }

    /// How many writes carried `needle` in their body. A comment's text is
    /// unique to it, so this is how many times it was sent.
    pub async fn times_sent(&self, needle: &str) -> usize {
        self.sent()
            .await
            .iter()
            .filter(|(method, _, body)| method != "GET" && body.contains(needle))
            .count()
    }

    /// [`Self::times_sent`] for a text as JSON writes it: a newline is `\n`.
    pub async fn times_sent_as_json(&self, text: &str) -> usize {
        let quoted = serde_json::to_string(text).unwrap();
        let inner = quoted.get(1..quoted.len() - 1).unwrap();
        self.times_sent(inner).await
    }

    /// The JSON of every write whose path contains `fragment`.
    pub async fn bodies_to(&self, fragment: &str) -> Vec<Value> {
        self.sent()
            .await
            .iter()
            .filter(|(method, path, _)| method != "GET" && path.contains(fragment))
            .filter_map(|(_, _, body)| serde_json::from_str(body).ok())
            .collect()
    }

    /// How many requests used `method` on a path that contains `fragment`.
    pub async fn count(&self, method: &str, fragment: &str) -> usize {
        self.sent()
            .await
            .iter()
            .filter(|(sent_method, sent_path, _)| {
                sent_method == method && sent_path.contains(fragment)
            })
            .count()
    }

    /// How many requests of any kind were a write.
    pub async fn writes(&self) -> usize {
        self.sent()
            .await
            .iter()
            .filter(|(method, path, body)| {
                // A GraphQL query is a POST that writes nothing.
                method != "GET" && !(path.ends_with("/graphql") && !body.contains("mutation"))
            })
            .count()
    }

    /// How many times a review was finished: GitHub's review request, GitLab's
    /// publish of its draft notes.
    pub async fn reviews_published(&self) -> usize {
        match self.which {
            Which::GitHub => self.count("POST", "/pulls/12/reviews").await,
            Which::GitLab => self.count("POST", "/draft_notes/bulk_publish").await,
        }
    }

    // --- Mounting recorded responses, forge by forge -------------------

    pub async fn mount_whoami(&self) {
        match self.which {
            Which::GitHub => github::whoami(&self.server).await,
            Which::GitLab => gitlab::whoami(&self.server).await,
        }
    }

    pub async fn mount_change_request(&self) {
        match self.which {
            Which::GitHub => github::change_request(&self.server).await,
            Which::GitLab => gitlab::change_request(&self.server).await,
        }
    }

    pub async fn mount_files(&self) {
        match self.which {
            Which::GitHub => github::files(&self.server).await,
            Which::GitLab => gitlab::files(&self.server).await,
        }
    }

    pub async fn mount_many_files(&self) {
        match self.which {
            Which::GitHub => github::many_files(&self.server).await,
            Which::GitLab => gitlab::many_files(&self.server).await,
        }
    }

    pub async fn mount_file_text(&self, file: &str, commit: &str, bytes: &[u8]) {
        match self.which {
            Which::GitHub => github::file_text(&self.server, file, commit, bytes.to_vec()).await,
            Which::GitLab => gitlab::file_text(&self.server, file, commit, bytes.to_vec()).await,
        }
    }

    pub async fn mount_missing_file(&self, file: &str, commit: &str) {
        match self.which {
            Which::GitHub => github::missing_file(&self.server, file, commit).await,
            Which::GitLab => gitlab::missing_file(&self.server, file, commit).await,
        }
    }

    pub async fn mount_commits(&self) {
        match self.which {
            Which::GitHub => github::commits(&self.server).await,
            Which::GitLab => gitlab::commits(&self.server).await,
        }
    }

    pub async fn mount_threads(&self) {
        match self.which {
            Which::GitHub => github::threads(&self.server).await,
            Which::GitLab => gitlab::threads(&self.server).await,
        }
    }

    pub async fn mount_timeline(&self) {
        match self.which {
            Which::GitHub => github::timeline(&self.server).await,
            Which::GitLab => gitlab::timeline(&self.server).await,
        }
    }

    /// What the head check before a write reads: the change request, whose
    /// head is `sha`.
    pub async fn mount_head(&self, sha: &str) {
        match self.which {
            Which::GitHub => github::head(&self.server, sha).await,
            Which::GitLab => gitlab::head(&self.server, sha).await,
        }
    }

    /// Every endpoint a review is published through, answering as success
    /// except for what `flaky` says.
    pub async fn mount_publishing(&self, flaky: Flaky) {
        match self.which {
            Which::GitHub => github::publishing(&self.server, flaky).await,
            Which::GitLab => gitlab::publishing(&self.server, flaky).await,
        }
    }

    /// A review of the very content sent before is already on the forge: on
    /// GitHub, a review whose summary is `body` (the first try's, marker
    /// and all); on GitLab, no draft notes left, because they were published.
    pub async fn mount_published_already(&self, body: &str) {
        match self.which {
            Which::GitHub => github::published_already(&self.server, body).await,
            Which::GitLab => gitlab::published_already(&self.server, body).await,
        }
    }

    pub async fn mount_comment_now(&self) {
        match self.which {
            Which::GitHub => github::comment_now(&self.server).await,
            Which::GitLab => gitlab::comment_now(&self.server).await,
        }
    }

    pub async fn mount_resolution(&self) {
        match self.which {
            Which::GitHub => github::resolution(&self.server).await,
            Which::GitLab => gitlab::resolution(&self.server).await,
        }
    }

    pub async fn mount_conversation_comment(&self) {
        match self.which {
            Which::GitHub => github::conversation_comment(&self.server).await,
            Which::GitLab => gitlab::conversation_comment(&self.server).await,
        }
    }

    pub async fn mount_list(&self) {
        match self.which {
            Which::GitHub => github::list(&self.server).await,
            Which::GitLab => gitlab::list(&self.server).await,
        }
    }

    /// The id of an existing code thread on this forge, which replies go to.
    pub fn thread_id(&self) -> ForgeThreadId {
        ForgeThreadId::new(match self.which {
            Which::GitHub => github::THREAD_ID,
            Which::GitLab => gitlab::THREAD_ID,
        })
    }

    /// The review the publishing scenarios send: a summary, a verdict, two
    /// comments on lines (the first with a suggestion), a reply, and a
    /// comment on a whole file.
    pub fn standard_review(&self) -> OutgoingReview {
        let head = commit(HEAD);
        let comment =
            |local_id: &str, body: &str, suggestion: Option<&str>, target: OutgoingTarget| {
                OutgoingComment {
                    local_id: local_id.to_owned(),
                    body: body.to_owned(),
                    suggestion: suggestion.map(str::to_owned),
                    target,
                    forge_id: None,
                }
            };
        OutgoingReview {
            submission: SUBMISSION.to_owned(),
            head: head.clone(),
            body: "Overall: good.".to_owned(),
            body_forge_id: None,
            verdict: ReviewVerdict::Approve,
            comments: vec![
                comment(
                    "c1",
                    "Thread comment A",
                    Some("let n = 2;\n"),
                    OutgoingTarget::Thread {
                        position: lines("src/a.rs", 7, 7),
                        head: head.clone(),
                    },
                ),
                comment(
                    "c2",
                    "Thread comment B",
                    None,
                    OutgoingTarget::Thread {
                        position: lines("src/a.rs", 20, 22),
                        head: head.clone(),
                    },
                ),
                comment(
                    "c3",
                    "Reply one",
                    None,
                    OutgoingTarget::Reply {
                        thread: self.thread_id(),
                        resolve_thread: false,
                    },
                ),
                comment(
                    "c4",
                    "File comment C",
                    None,
                    OutgoingTarget::Thread {
                        position: DiffPosition::file(path("docs/new.md"), None),
                        head,
                    },
                ),
            ],
        }
    }
}

pub fn fast() -> Pacing {
    Pacing {
        write_gap: Duration::ZERO,
        max_wait: Duration::from_secs(5),
    }
}

/// Lines `first..=last` of the new version of a file, as a position.
pub fn lines(file: &str, first: u32, last: u32) -> DiffPosition {
    let point = |line| LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    };
    DiffPosition {
        path: path(file),
        old_path: None,
        target: PositionTarget::Lines {
            start: point(first),
            end: point(last),
        },
    }
}

/// What a publishing scenario heard, in order.
#[derive(Default)]
pub struct Recorder {
    pub landed: Mutex<Vec<(String, String)>>,
    pub failed: Mutex<Vec<(String, String)>>,
    pub summary: Mutex<Option<String>>,
}

impl PublishProgress for Recorder {
    fn landed(&self, local_comment_id: &str, forge_id: &str) {
        self.landed
            .lock()
            .unwrap()
            .push((local_comment_id.to_owned(), forge_id.to_owned()));
    }

    fn failed(&self, local_comment_id: &str, error: &str) {
        self.failed
            .lock()
            .unwrap()
            .push((local_comment_id.to_owned(), error.to_owned()));
    }

    fn summary_landed(&self, forge_id: &str) {
        *self.summary.lock().unwrap() = Some(forge_id.to_owned());
    }
}

impl Recorder {
    pub fn landed_ids(&self) -> Vec<String> {
        self.landed
            .lock()
            .unwrap()
            .iter()
            .map(|(local, _)| local.clone())
            .collect()
    }

    /// The id the summary landed under, if it was told.
    pub fn summary_forge_id(&self) -> Option<String> {
        self.summary.lock().unwrap().clone()
    }

    pub fn forge_id_of(&self, local_id: &str) -> Option<String> {
        self.landed
            .lock()
            .unwrap()
            .iter()
            .find(|(local, _)| local == local_id)
            .map(|(_, forge)| forge.clone())
    }

    pub fn failed_ids(&self) -> Vec<String> {
        self.failed
            .lock()
            .unwrap()
            .iter()
            .map(|(local, _)| local.clone())
            .collect()
    }
}

/// A recorded response, from `tests/fixtures/<forge>/<name>`.
pub fn fixture(forge: &str, name: &str) -> Value {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(forge)
        .join(name);
    let text = std::fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("fixture {}: {error}", file.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("fixture {}: {error}", file.display()))
}
