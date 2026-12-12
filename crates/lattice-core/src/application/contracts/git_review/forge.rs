//! A review's code host and the change request it is linked to, on the wire
//! (docs/design/2026-12-11-review.md §11.10).
//!
//! Everything here is forge-neutral: a pull request and a merge request are a
//! change request, a thread is a thread, and what a host lets a review do is
//! a capabilities object. The page has no GitHub or GitLab code paths; the
//! one place that says which is which is its label table.
//!
//! Nothing that identifies a person on the wire is a remote address the page
//! could load: an avatar is a data URL the backend fetched, or absent
//! (§13). The mappings here leave it absent; the feature fills it in.
//!
//! A DTO is a shape and nothing more. What the page sends goes through the
//! domain's constructors, so a refusal reaches the person in the domain's
//! words as `AppError::InvalidInput`.

use crate::application::ports::forge::{
    ChangeRequest, ChangeRequestSummary, ChecksSummary, ForgeProject, ForgeUser, TimelineItem,
};
use crate::domain::git_review::forge::{
    forge_reference, ChangeRequestState, ChecksState, ForgeCapabilities, ReviewerVerdict,
};
use crate::domain::git_review::{ChangeRequestRef, ForgeAuthor, ForgeHost, ForgeKind, ProjectPath};
use crate::shared::error::AppError;
use serde::{Deserialize, Serialize};

/// Which forge a host is. The page names it only in its label table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKindDto {
    Github,
    Gitlab,
}

impl From<ForgeKind> for ForgeKindDto {
    fn from(kind: ForgeKind) -> Self {
        match kind {
            ForgeKind::GitHub => Self::Github,
            ForgeKind::GitLab => Self::Gitlab,
        }
    }
}

impl From<ForgeKindDto> for ForgeKind {
    fn from(kind: ForgeKindDto) -> Self {
        match kind {
            ForgeKindDto::Github => Self::GitHub,
            ForgeKindDto::Gitlab => Self::GitLab,
        }
    }
}

/// What a host lets a review do. A button reads one of these, never the
/// forge's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCapabilitiesDto {
    pub approve: bool,
    pub request_changes: bool,
    pub resolve_threads: bool,
    pub multi_line: bool,
    pub file_comments: bool,
    pub suggestions: bool,
    pub pending_reviews: bool,
    /// Nothing may be published to the host: its token can't write, or the
    /// person chose so. Publish controls stay hidden.
    pub read_only: bool,
}

impl From<ForgeCapabilities> for ForgeCapabilitiesDto {
    fn from(capabilities: ForgeCapabilities) -> Self {
        let ForgeCapabilities {
            approve,
            request_changes,
            resolve_threads,
            multi_line,
            file_comments,
            suggestions,
            pending_reviews,
            read_only,
        } = capabilities;
        Self {
            approve,
            request_changes,
            resolve_threads,
            multi_line,
            file_comments,
            suggestions,
            pending_reviews,
            read_only,
        }
    }
}

/// A code host the person has added (or can add: github.com and gitlab.com
/// are always listed). The token is never here, only whether one is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ForgeHostDto {
    pub host: String,
    pub kind: ForgeKindDto,
    pub api_base: String,
    pub web_base: String,
    /// Other names the host goes by, such as SSH config aliases.
    pub aliases: Vec<String>,
    /// Who the token was last found to belong to.
    pub username: Option<String>,
    pub read_only: bool,
    pub has_token: bool,
    /// When the token was last tested, Unix milliseconds.
    pub verified_at: Option<i64>,
}

/// A person on a code host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ForgeUserDto {
    pub login: String,
    pub name: Option<String>,
    /// A data URL the backend fetched; the page never loads an address from
    /// a host (design §13). Absent until it has.
    pub avatar: Option<String>,
    pub web_url: Option<String>,
}

impl From<&ForgeUser> for ForgeUserDto {
    fn from(user: &ForgeUser) -> Self {
        Self {
            login: user.login.clone(),
            name: user.name.clone(),
            avatar: None,
            web_url: user.web_url.clone(),
        }
    }
}

impl From<&ForgeAuthor> for ForgeUserDto {
    fn from(author: &ForgeAuthor) -> Self {
        Self {
            login: author.login.clone(),
            name: author.name.clone(),
            avatar: None,
            web_url: author.web_url.clone(),
        }
    }
}

/// A project on a configured host that one of a repository's remotes names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProjectDto {
    pub host: String,
    pub kind: ForgeKindDto,
    pub path: String,
    pub web_url: String,
}

impl From<&ForgeProject> for ForgeProjectDto {
    fn from(project: &ForgeProject) -> Self {
        Self {
            host: project.host.as_str().to_owned(),
            kind: project.kind.into(),
            path: project.path.as_str().to_owned(),
            web_url: project.web_url.clone(),
        }
    }
}

/// One change request: host, project and number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestRefDto {
    pub host: String,
    pub project: String,
    pub number: u64,
}

impl From<&ChangeRequestRef> for ChangeRequestRefDto {
    fn from(request: &ChangeRequestRef) -> Self {
        Self {
            host: request.host.as_str().to_owned(),
            project: request.project.as_str().to_owned(),
            number: request.number,
        }
    }
}

impl TryFrom<&ChangeRequestRefDto> for ChangeRequestRef {
    type Error = AppError;

    fn try_from(dto: &ChangeRequestRefDto) -> Result<Self, AppError> {
        Ok(Self::new(
            ForgeHost::parse(&dto.host)?,
            ProjectPath::parse(&dto.project)?,
            dto.number,
        )?)
    }
}

/// Where a change request stands. A draft is a state of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ChangeRequestStateDto {
    Open,
    Draft,
    Merged,
    Closed,
}

impl From<ChangeRequestState> for ChangeRequestStateDto {
    fn from(state: ChangeRequestState) -> Self {
        match state {
            ChangeRequestState::Open => Self::Open,
            ChangeRequestState::Draft => Self::Draft,
            ChangeRequestState::Merged => Self::Merged,
            ChangeRequestState::Closed => Self::Closed,
        }
    }
}

/// A change request in a list, and the first lines of its page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestSummaryDto {
    #[serde(rename = "ref")]
    pub request: ChangeRequestRefDto,
    /// How the host names it: `#12` or `!12`.
    pub reference: String,
    pub title: String,
    pub author: ForgeUserDto,
    pub state: ChangeRequestStateDto,
    /// The state is `draft`. Nobody is asked to review a draft.
    pub draft: bool,
    /// Unix milliseconds.
    pub updated_at: i64,
    /// The token's user has been asked to review it.
    pub review_requested: bool,
}

impl ChangeRequestSummaryDto {
    pub fn new(summary: &ChangeRequestSummary, kind: ForgeKind) -> Self {
        Self {
            request: ChangeRequestRefDto::from(&summary.cr),
            reference: forge_reference(kind, summary.cr.number),
            title: summary.title.clone(),
            author: ForgeUserDto::from(&summary.author),
            state: summary.state.into(),
            draft: summary.state == ChangeRequestState::Draft,
            updated_at: summary.updated_at,
            review_requested: summary.review_requested,
        }
    }
}

/// What one reviewer has said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewerVerdictDto {
    Approved,
    ChangesRequested,
    Commented,
    Requested,
}

impl From<ReviewerVerdict> for ReviewerVerdictDto {
    fn from(verdict: ReviewerVerdict) -> Self {
        match verdict {
            ReviewerVerdict::Approved => Self::Approved,
            ReviewerVerdict::ChangesRequested => Self::ChangesRequested,
            ReviewerVerdict::Commented => Self::Commented,
            ReviewerVerdict::Requested => Self::Requested,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerDto {
    pub user: ForgeUserDto,
    pub verdict: ReviewerVerdictDto,
}

/// Where a change request's checks (or pipeline) stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ChecksStateDto {
    Passed,
    Failed,
    Pending,
}

impl From<ChecksState> for ChecksStateDto {
    fn from(state: ChecksState) -> Self {
        match state {
            ChecksState::Passed => Self::Passed,
            ChecksState::Failed => Self::Failed,
            ChecksState::Pending => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChecksDto {
    pub state: ChecksStateDto,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    pub web_url: Option<String>,
}

impl From<&ChecksSummary> for ChecksDto {
    fn from(checks: &ChecksSummary) -> Self {
        Self {
            state: checks.state.into(),
            passed: checks.passed,
            failed: checks.failed,
            pending: checks.pending,
            web_url: checks.web_url.clone(),
        }
    }
}

/// A change request as its page shows it: the summary's fields, spelled out
/// rather than flattened so the generated TypeScript stays one plain object
/// type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestDto {
    #[serde(rename = "ref")]
    pub request: ChangeRequestRefDto,
    pub reference: String,
    pub title: String,
    pub author: ForgeUserDto,
    pub state: ChangeRequestStateDto,
    pub draft: bool,
    pub updated_at: i64,
    pub review_requested: bool,
    /// Markdown, untrusted: the page sanitizes it before it renders it.
    pub description_md: String,
    pub source_branch: String,
    pub target_branch: String,
    /// The merge base the request is compared from.
    pub base_sha: String,
    /// The target branch's tip.
    pub start_sha: String,
    pub head_sha: String,
    pub web_url: String,
    pub labels: Vec<String>,
    pub reviewers: Vec<ReviewerDto>,
    pub checks: Option<ChecksDto>,
    /// How many commits it has: at least this many when the host's list was
    /// cut short.
    pub commits: u32,
    pub capabilities: ForgeCapabilitiesDto,
    pub created_at: i64,
}

impl ChangeRequestDto {
    pub fn new(request: &ChangeRequest, kind: ForgeKind, capabilities: ForgeCapabilities) -> Self {
        let summary = ChangeRequestSummaryDto::new(&request.summary, kind);
        Self {
            request: summary.request,
            reference: summary.reference,
            title: summary.title,
            author: summary.author,
            state: summary.state,
            draft: summary.draft,
            updated_at: summary.updated_at,
            review_requested: summary.review_requested,
            description_md: request.description_md.clone(),
            source_branch: request.source_branch.clone(),
            target_branch: request.target_branch.clone(),
            base_sha: request.revisions.base.as_str().to_owned(),
            start_sha: request.revisions.start.as_str().to_owned(),
            head_sha: request.revisions.head.as_str().to_owned(),
            web_url: request.web_url.clone(),
            labels: request.labels.clone(),
            reviewers: request
                .reviewers
                .iter()
                .map(|reviewer| ReviewerDto {
                    user: ForgeUserDto::from(&reviewer.user),
                    verdict: reviewer.verdict.into(),
                })
                .collect(),
            checks: request.checks.as_ref().map(ChecksDto::from),
            commits: request.commits,
            capabilities: capabilities.into(),
            created_at: request.created_at,
        }
    }
}

/// One entry of a change request's conversation, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineItemDto {
    Comment {
        id: String,
        author: ForgeUserDto,
        #[serde(rename = "bodyMd")]
        body_md: String,
        at: i64,
        #[serde(rename = "webUrl")]
        web_url: Option<String>,
    },
    Review {
        author: ForgeUserDto,
        verdict: ReviewerVerdictDto,
        #[serde(rename = "bodyMd")]
        body_md: String,
        at: i64,
    },
    Commits {
        count: u32,
        #[serde(rename = "headSha")]
        head_sha: String,
        at: i64,
    },
    State {
        state: ChangeRequestStateDto,
        by: Option<ForgeUserDto>,
        at: i64,
    },
}

impl From<&TimelineItem> for TimelineItemDto {
    fn from(item: &TimelineItem) -> Self {
        match item {
            TimelineItem::Comment {
                id,
                author,
                body_md,
                at,
                url,
            } => Self::Comment {
                id: id.clone(),
                author: ForgeUserDto::from(author),
                body_md: body_md.clone(),
                at: *at,
                web_url: url.clone(),
            },
            TimelineItem::Review {
                author,
                verdict,
                body_md,
                at,
            } => Self::Review {
                author: ForgeUserDto::from(author),
                verdict: (*verdict).into(),
                body_md: body_md.clone(),
                at: *at,
            },
            TimelineItem::Commits { count, head, at } => Self::Commits {
                count: *count,
                head_sha: head.as_str().to_owned(),
                at: *at,
            },
            TimelineItem::State { state, by, at } => Self::State {
                state: (*state).into(),
                by: by.as_ref().map(ForgeUserDto::from),
                at: *at,
            },
        }
    }
}

/// The conversation as it was read: what the host holds, and whether the
/// host held more than Lattice reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TimelineDto {
    pub items: Vec<TimelineItemDto>,
    /// The host held more than Lattice reads, so the newest entries are
    /// missing.
    pub truncated: bool,
}

/// Which change requests a list asks for. Flags combine: a request must
/// satisfy all that are set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestQueryDto {
    pub review_requested: bool,
    pub mine: bool,
    /// Not merged or closed. Off lists every state.
    pub open: bool,
    pub text: Option<String>,
}

/// What a sync of a linked review found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcomeDto {
    /// Something the page shows changed: a thread, a comment, the request.
    pub changed: bool,
    pub new_threads: u32,
    pub updated_threads: u32,
    pub removed_threads: u32,
    /// The change request has commits the latest round does not: refresh to
    /// read them.
    pub head_moved: bool,
}

/// Where a review's latest round was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ReviewSourceDto {
    /// The repository on disk.
    Local,
    /// The code host's API.
    Forge,
}

/// How a thread started, as a discussion shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum OriginDto {
    Local,
    Forge,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::ports::forge::{CrRevisions, ReviewerStatus};
    use crate::domain::git_review::CommitId;
    use serde_json::json;

    fn user(login: &str) -> ForgeUser {
        ForgeUser {
            login: login.to_owned(),
            name: Some("Alice".to_owned()),
            avatar_url: Some("https://avatars.example/u/1".to_owned()),
            web_url: Some(format!("https://git.example/{login}")),
        }
    }

    fn cr_ref() -> ChangeRequestRef {
        ChangeRequestRef::new(
            ForgeHost::parse("github.com").unwrap(),
            ProjectPath::parse("Owner/Repo").unwrap(),
            128,
        )
        .unwrap()
    }

    fn summary(state: ChangeRequestState) -> ChangeRequestSummary {
        ChangeRequestSummary {
            cr: cr_ref(),
            title: "Add column strip".to_owned(),
            author: user("alice"),
            state,
            updated_at: 1_700_000_000_000,
            review_requested: true,
        }
    }

    fn request() -> ChangeRequest {
        let commit = |digit: char| CommitId::parse(&digit.to_string().repeat(40)).unwrap();
        ChangeRequest {
            summary: summary(ChangeRequestState::Open),
            description_md: "Does the thing".to_owned(),
            source_branch: "feat/review".to_owned(),
            target_branch: "main".to_owned(),
            revisions: CrRevisions {
                base: commit('a'),
                start: commit('b'),
                head: commit('c'),
            },
            web_url: "https://github.com/Owner/Repo/pull/128".to_owned(),
            labels: vec!["ui".to_owned()],
            reviewers: vec![ReviewerStatus {
                user: user("bob"),
                verdict: ReviewerVerdict::ChangesRequested,
            }],
            checks: Some(ChecksSummary {
                state: ChecksState::Failed,
                passed: 11,
                failed: 1,
                pending: 0,
                web_url: None,
            }),
            commits: 3,
            created_at: 1_699_000_000_000,
        }
    }

    #[test]
    fn a_summary_says_how_the_host_names_the_request_and_never_shows_an_address_to_load() {
        let dto =
            ChangeRequestSummaryDto::new(&summary(ChangeRequestState::Draft), ForgeKind::GitLab);
        let json = serde_json::to_value(&dto).unwrap();
        assert_eq!(json["reference"], "!128");
        assert_eq!(json["draft"], true);
        assert_eq!(json["state"], "draft");
        assert_eq!(
            json["ref"],
            json!({"host": "github.com", "project": "Owner/Repo", "number": 128})
        );
        assert_eq!(json["reviewRequested"], true);
        assert_eq!(json["updatedAt"], 1_700_000_000_000_i64);
        assert!(json["author"]["avatar"].is_null());
        assert!(
            !json.to_string().contains("avatars.example"),
            "the page must never be handed an address a host serves a picture from"
        );
    }

    #[test]
    fn a_change_request_spells_out_the_summary_and_what_the_overview_shows() {
        let dto = ChangeRequestDto::new(
            &request(),
            ForgeKind::GitHub,
            ForgeCapabilities {
                approve: true,
                ..ForgeCapabilities::default()
            },
        );
        let json = serde_json::to_value(&dto).unwrap();
        for key in [
            "ref",
            "reference",
            "title",
            "author",
            "state",
            "draft",
            "updatedAt",
            "reviewRequested",
            "descriptionMd",
            "sourceBranch",
            "targetBranch",
            "baseSha",
            "startSha",
            "headSha",
            "webUrl",
            "labels",
            "reviewers",
            "checks",
            "commits",
            "capabilities",
            "createdAt",
        ] {
            assert!(json.get(key).is_some(), "{key} is on the wire");
        }
        assert_eq!(json["reference"], "#128");
        assert_eq!(json["baseSha"], "a".repeat(40));
        assert_eq!(json["headSha"], "c".repeat(40));
        assert_eq!(json["reviewers"][0]["verdict"], "changesRequested");
        assert_eq!(json["checks"]["state"], "failed");
        assert_eq!(json["capabilities"]["approve"], true);
        assert_eq!(json["capabilities"]["requestChanges"], false);
        assert_eq!(json["commits"], 3);
    }

    #[test]
    fn the_conversation_is_tagged_by_what_each_entry_is() {
        let commit = CommitId::parse(&"d".repeat(40)).unwrap();
        let items = [
            TimelineItem::Comment {
                id: "9".to_owned(),
                author: user("alice"),
                body_md: "Ready".to_owned(),
                at: 1,
                url: Some("https://git.example/c/9".to_owned()),
            },
            TimelineItem::Review {
                author: user("bob"),
                verdict: ReviewerVerdict::Approved,
                body_md: String::new(),
                at: 2,
            },
            TimelineItem::Commits {
                count: 2,
                head: commit,
                at: 3,
            },
            TimelineItem::State {
                state: ChangeRequestState::Merged,
                by: None,
                at: 4,
            },
        ];
        let json =
            serde_json::to_value(items.iter().map(TimelineItemDto::from).collect::<Vec<_>>())
                .unwrap();
        assert_eq!(json[0]["kind"], "comment");
        assert_eq!(json[0]["bodyMd"], "Ready");
        assert_eq!(json[0]["webUrl"], "https://git.example/c/9");
        assert_eq!(json[1]["kind"], "review");
        assert_eq!(json[1]["verdict"], "approved");
        assert_eq!(json[2]["kind"], "commits");
        assert_eq!(json[2]["headSha"], "d".repeat(40));
        assert_eq!(json[3]["kind"], "state");
        assert_eq!(json[3]["state"], "merged");
        assert!(json[3]["by"].is_null());
    }

    #[test]
    fn a_host_and_a_request_the_page_names_go_through_the_domain() {
        let good = ChangeRequestRefDto {
            host: "GitHub.com".to_owned(),
            project: "o/r".to_owned(),
            number: 3,
        };
        let parsed = ChangeRequestRef::try_from(&good).unwrap();
        assert_eq!(parsed.host.as_str(), "github.com");
        assert_eq!(ChangeRequestRefDto::from(&parsed).host, "github.com");
        for (host, project, number) in [
            ("not a host", "o/r", 1),
            ("github.com", "justone", 1),
            ("github.com", "o/r", 0),
        ] {
            let bad = ChangeRequestRefDto {
                host: host.to_owned(),
                project: project.to_owned(),
                number,
            };
            assert!(
                matches!(
                    ChangeRequestRef::try_from(&bad),
                    Err(AppError::InvalidInput(_))
                ),
                "{bad:?} must be refused"
            );
        }
    }

    #[test]
    fn the_kinds_and_states_keep_the_spellings_the_page_reads() {
        assert_eq!(
            serde_json::to_value(ForgeKindDto::Github).unwrap(),
            "github"
        );
        assert_eq!(
            serde_json::to_value(ForgeKindDto::Gitlab).unwrap(),
            "gitlab"
        );
        assert_eq!(
            ForgeKind::from(ForgeKindDto::from(ForgeKind::GitLab)),
            ForgeKind::GitLab
        );
        for (state, spelling) in [
            (ChangeRequestState::Open, "open"),
            (ChangeRequestState::Draft, "draft"),
            (ChangeRequestState::Merged, "merged"),
            (ChangeRequestState::Closed, "closed"),
        ] {
            assert_eq!(
                serde_json::to_value(ChangeRequestStateDto::from(state)).unwrap(),
                spelling
            );
        }
        for (verdict, spelling) in [
            (ReviewerVerdict::Approved, "approved"),
            (ReviewerVerdict::ChangesRequested, "changesRequested"),
            (ReviewerVerdict::Commented, "commented"),
            (ReviewerVerdict::Requested, "requested"),
        ] {
            assert_eq!(
                serde_json::to_value(ReviewerVerdictDto::from(verdict)).unwrap(),
                spelling
            );
        }
        assert_eq!(serde_json::to_value(OriginDto::Forge).unwrap(), "forge");
        assert_eq!(
            serde_json::to_value(ReviewSourceDto::Local).unwrap(),
            "local"
        );
    }
}
