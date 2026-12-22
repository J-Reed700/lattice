//! What GitHub sends, as Rust types, and the domain values made from it.
//!
//! Every field a response might leave out is optional or defaulted, and
//! nothing rejects a field it doesn't know: GitHub adds fields freely, and
//! this adapter reads only what it needs.

use lattice_core::application::ports::forge::ForgeUser;
use lattice_core::domain::git_review::forge::{ChangeRequestState, ReviewerVerdict};
use serde::Deserialize;

use crate::common::{ghost, web_address_field};

#[derive(Debug, Clone, Deserialize)]
pub(super) struct User {
    pub login: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default, deserialize_with = "web_address_field")]
    pub html_url: Option<String>,
}

impl From<User> for ForgeUser {
    fn from(user: User) -> Self {
        Self {
            login: user.login,
            name: user.name.filter(|name| !name.trim().is_empty()),
            avatar_url: user.avatar_url,
            web_url: user.html_url,
        }
    }
}

/// An author, or the ghost GitHub shows for a deleted account.
pub(super) fn author(user: Option<User>) -> ForgeUser {
    user.map_or_else(ghost, ForgeUser::from)
}

#[derive(Debug, Deserialize)]
pub(super) struct GitRef {
    #[serde(rename = "ref", default)]
    pub name: String,
    pub sha: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct Label {
    pub name: String,
}

/// A pull request, from the list or the single-request endpoint.
#[derive(Debug, Deserialize)]
pub(super) struct Pull {
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub user: Option<User>,
    pub created_at: String,
    pub updated_at: String,
    pub html_url: String,
    pub head: GitRef,
    pub base: GitRef,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub requested_reviewers: Vec<User>,
    #[serde(default)]
    pub commits: u32,
}

/// Just a pull request's head, for the check before a write.
#[derive(Debug, Deserialize)]
pub(super) struct PullHead {
    pub head: GitRef,
}

pub(super) fn state_of(state: &str, draft: bool, merged: bool) -> ChangeRequestState {
    if merged {
        ChangeRequestState::Merged
    } else if state == "closed" {
        ChangeRequestState::Closed
    } else if draft {
        ChangeRequestState::Draft
    } else {
        ChangeRequestState::Open
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct SearchResult {
    #[serde(default)]
    pub items: Vec<SearchItem>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SearchItem {
    pub number: u64,
    pub title: String,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub user: Option<User>,
    pub updated_at: String,
    #[serde(default)]
    pub pull_request: Option<SearchPull>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SearchPull {
    #[serde(default)]
    pub merged_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ShaOnly {
    pub sha: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct Compare {
    pub merge_base_commit: ShaOnly,
}

#[derive(Debug, Deserialize)]
pub(super) struct PullFile {
    pub filename: String,
    pub status: String,
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default)]
    pub previous_filename: Option<String>,
    #[serde(default)]
    pub changes: u32,
}

/// One entry of a directory listing, or the one entry of a file's.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct ContentEntry {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// The contents endpoint answers a directory with a list and a file with an
/// object.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum Contents {
    Directory(Vec<ContentEntry>),
    File(ContentEntry),
}

#[derive(Debug, Deserialize)]
pub(super) struct GitActor {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CommitData {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub author: Option<GitActor>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CommitItem {
    pub sha: String,
    pub commit: CommitData,
    #[serde(default)]
    pub parents: Vec<ShaOnly>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Review {
    pub id: u64,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub body: Option<String>,
    pub state: String,
    #[serde(default)]
    pub submitted_at: Option<String>,
    #[serde(default, deserialize_with = "web_address_field")]
    pub html_url: Option<String>,
}

/// A review's state as a reviewer's verdict. A dismissed or still-pending
/// review says nothing.
pub(super) fn verdict_of(state: &str) -> Option<ReviewerVerdict> {
    match state {
        "APPROVED" => Some(ReviewerVerdict::Approved),
        "CHANGES_REQUESTED" => Some(ReviewerVerdict::ChangesRequested),
        "COMMENTED" => Some(ReviewerVerdict::Commented),
        _ => None,
    }
}

/// A comment on the conversation tab.
#[derive(Debug, Deserialize)]
pub(super) struct IssueComment {
    pub id: u64,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub body: Option<String>,
    pub created_at: String,
    #[serde(default, deserialize_with = "web_address_field")]
    pub html_url: Option<String>,
}

/// A comment on code, as the REST endpoints give it.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct ReviewComment {
    pub id: u64,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub body: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, deserialize_with = "web_address_field")]
    pub html_url: Option<String>,
}

/// What submitting a review answers with.
#[derive(Debug, Deserialize)]
pub(super) struct SubmittedReviewReply {
    pub id: u64,
    #[serde(default, deserialize_with = "web_address_field")]
    pub html_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Event {
    pub event: String,
    #[serde(default)]
    pub actor: Option<User>,
    pub created_at: String,
}

/// A timeline event as the state it put the request in.
pub(super) fn state_after(event: &str) -> Option<ChangeRequestState> {
    match event {
        "closed" => Some(ChangeRequestState::Closed),
        "reopened" | "ready_for_review" => Some(ChangeRequestState::Open),
        "merged" => Some(ChangeRequestState::Merged),
        "convert_to_draft" => Some(ChangeRequestState::Draft),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct CheckRuns {
    /// How many runs the commit has in all, however many came on this page.
    #[serde(default)]
    pub total_count: u32,
    #[serde(default)]
    pub check_runs: Vec<CheckRun>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CheckRun {
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
}

/// A commit's legacy statuses (what CI that predates check runs reports),
/// combined.
#[derive(Debug, Deserialize)]
pub(super) struct CombinedStatus {
    #[serde(default)]
    pub total_count: u32,
    #[serde(default)]
    pub statuses: Vec<StatusItem>,
}

#[derive(Debug, Deserialize)]
pub(super) struct StatusItem {
    pub state: String,
}

// --- GraphQL -----------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadsData {
    pub repository: Option<ThreadsRepository>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadsRepository {
    pub pull_request: Option<ThreadsPull>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadsPull {
    pub head_ref_oid: String,
    pub review_threads: ThreadConnection,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadConnection {
    pub page_info: PageInfo,
    #[serde(default)]
    pub nodes: Vec<Option<GqlThread>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageInfo {
    #[serde(default)]
    pub has_next_page: bool,
    #[serde(default)]
    pub end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlThread {
    pub id: String,
    #[serde(default)]
    pub is_resolved: bool,
    #[serde(default)]
    pub is_outdated: bool,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub original_line: Option<u32>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub original_start_line: Option<u32>,
    #[serde(default)]
    pub diff_side: Option<String>,
    #[serde(default)]
    pub start_diff_side: Option<String>,
    #[serde(default)]
    pub subject_type: Option<String>,
    pub comments: GqlComments,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlComments {
    /// How many comments the thread has in all.
    #[serde(default)]
    pub total_count: u32,
    #[serde(default)]
    pub page_info: PageInfo,
    #[serde(default)]
    pub nodes: Vec<Option<GqlComment>>,
}

/// GitHub GraphQL's `BigInt` (`fullDatabaseId`) is serialized as a JSON string,
/// while legacy `Int` (`databaseId`) is a JSON number; accept either (or `null`).
fn bigint_field<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct BigIntVisitor;

    impl serde::de::Visitor<'_> for BigIntVisitor {
        type Value = Option<u64>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a 64-bit unsigned integer, numeric string, or null")
        }

        fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E> {
            Ok(Some(value))
        }

        fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            u64::try_from(value)
                .map(Some)
                .map_err(|_| E::invalid_value(serde::de::Unexpected::Signed(value), &self))
        }

        fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<u64>()
                .map(Some)
                .map_err(|_| E::invalid_value(serde::de::Unexpected::Str(value), &self))
        }
    }

    deserializer.deserialize_any(BigIntVisitor)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadCommentsData {
    pub node: Option<ThreadCommentsNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadCommentsNode {
    pub comments: Option<GqlComments>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlComment {
    /// `PENDING` for a comment of the viewer's unfinished review, else
    /// `SUBMITTED`.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "bigint_field")]
    pub full_database_id: Option<u64>,
    #[serde(default, deserialize_with = "bigint_field")]
    pub database_id: Option<u64>,
    #[serde(default, deserialize_with = "web_address_field")]
    pub url: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub author: Option<GqlActor>,
    #[serde(default)]
    pub commit: Option<GqlCommit>,
    #[serde(default)]
    pub original_commit: Option<GqlCommit>,
}

impl GqlComment {
    pub(super) fn comment_id(&self) -> Option<u64> {
        self.full_database_id.or(self.database_id)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlActor {
    pub login: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default, deserialize_with = "web_address_field")]
    pub url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl From<GqlActor> for ForgeUser {
    fn from(actor: GqlActor) -> Self {
        Self {
            login: actor.login,
            name: actor.name.filter(|name| !name.trim().is_empty()),
            avatar_url: actor.avatar_url,
            web_url: actor.url,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct GqlCommit {
    pub oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RootCommentData {
    pub node: Option<RootCommentNode>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RootCommentNode {
    pub comments: Option<RootComments>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RootComments {
    #[serde(default)]
    pub nodes: Vec<Option<RootComment>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RootComment {
    #[serde(default, deserialize_with = "bigint_field")]
    pub full_database_id: Option<u64>,
    #[serde(default, deserialize_with = "bigint_field")]
    pub database_id: Option<u64>,
}

impl RootComment {
    pub(super) fn comment_id(&self) -> Option<u64> {
        self.full_database_id.or(self.database_id)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResolveData {
    #[serde(alias = "resolveReviewThread", alias = "unresolveReviewThread")]
    pub payload: Option<ResolvePayload>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResolvePayload {
    pub thread: Option<ResolvedThread>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResolvedThread {
    #[serde(default)]
    pub is_resolved: bool,
}
