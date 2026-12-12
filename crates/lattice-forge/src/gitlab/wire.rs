//! What GitLab sends, as Rust types, and the domain values made from it.
//!
//! Every field a response might leave out is optional or defaulted, a `null`
//! where a list or a flag belongs reads as empty or false, and nothing
//! rejects a field it doesn't know: GitLab adds fields freely, and this
//! adapter reads only what it needs.

use lattice_core::application::ports::forge::ForgeUser;
use lattice_core::domain::git_review::forge::ChangeRequestState;
use serde::{Deserialize, Deserializer};

use crate::common::{ghost, web_address_field};

/// For a field GitLab may send as `null` where this adapter wants an empty
/// list, an empty string or `false`. `#[serde(default)]` alone covers only a
/// field that is missing.
fn or_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct User {
    #[serde(default)]
    pub id: u64,
    pub username: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default, deserialize_with = "web_address_field")]
    pub web_url: Option<String>,
}

impl From<&User> for ForgeUser {
    fn from(user: &User) -> Self {
        Self {
            login: user.username.clone(),
            name: user.name.clone().filter(|name| !name.trim().is_empty()),
            avatar_url: user.avatar_url.clone(),
            web_url: user.web_url.clone(),
        }
    }
}

impl From<User> for ForgeUser {
    fn from(user: User) -> Self {
        Self::from(&user)
    }
}

/// An author, or the ghost GitLab shows for a deleted account.
pub(super) fn author(user: Option<&User>) -> ForgeUser {
    user.map_or_else(ghost, ForgeUser::from)
}

/// The three commits a merge request is compared by. GitLab leaves them out
/// while it is still preparing a new merge request.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct DiffRefs {
    #[serde(default, deserialize_with = "or_default")]
    pub base_sha: String,
    #[serde(default, deserialize_with = "or_default")]
    pub start_sha: String,
    #[serde(default, deserialize_with = "or_default")]
    pub head_sha: String,
}

/// The pipeline of a merge request's head commit.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Pipeline {
    #[serde(default)]
    pub id: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub status: String,
    #[serde(default, deserialize_with = "web_address_field")]
    pub web_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Job {
    #[serde(default, deserialize_with = "or_default")]
    pub status: String,
    /// A job that may fail without failing its pipeline.
    #[serde(default, deserialize_with = "or_default")]
    pub allow_failure: bool,
}

/// A merge request, from the list or the single-request endpoint.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct MergeRequest {
    pub iid: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub state: String,
    #[serde(default, deserialize_with = "or_default")]
    pub draft: bool,
    /// What GitLab called `draft` before 14.0; both are sent for a while.
    #[serde(default, deserialize_with = "or_default")]
    pub work_in_progress: bool,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default, deserialize_with = "or_default")]
    pub source_branch: String,
    #[serde(default, deserialize_with = "or_default")]
    pub target_branch: String,
    #[serde(default, deserialize_with = "web_address_field")]
    pub web_url: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub labels: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub reviewers: Vec<User>,
    #[serde(default)]
    pub diff_refs: Option<DiffRefs>,
    #[serde(default)]
    pub head_pipeline: Option<Pipeline>,
}

impl MergeRequest {
    pub(super) fn is_draft(&self) -> bool {
        self.draft || self.work_in_progress
    }
}

/// Just a merge request's `diff_refs`, for the check before a write.
#[derive(Debug, Deserialize)]
pub(super) struct RefsOnly {
    #[serde(default)]
    pub diff_refs: Option<DiffRefs>,
}

/// GitLab's states are `opened`, `closed`, `locked` (closed while a merge is
/// being prepared) and `merged`; a draft is an opened request with the flag.
pub(super) fn state_of(state: &str, draft: bool) -> ChangeRequestState {
    match state {
        "merged" => ChangeRequestState::Merged,
        "closed" | "locked" => ChangeRequestState::Closed,
        _ if draft => ChangeRequestState::Draft,
        _ => ChangeRequestState::Open,
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Approvals {
    #[serde(default, deserialize_with = "or_default")]
    pub approved_by: Vec<Approver>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Approver {
    #[serde(default)]
    pub user: Option<User>,
}

/// One changed file of a merge request, from `/diffs` or `/changes`.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct DiffEntry {
    #[serde(default, deserialize_with = "or_default")]
    pub old_path: String,
    #[serde(default, deserialize_with = "or_default")]
    pub new_path: String,
    /// The file's mode before, as an octal string; `0` when the file was
    /// added.
    #[serde(default)]
    pub a_mode: Option<String>,
    /// The file's mode after; `0` when the file was deleted.
    #[serde(default)]
    pub b_mode: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub new_file: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub renamed_file: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub deleted_file: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub diff: String,
    /// GitLab left the diff out because it is large: an empty `diff` then
    /// says nothing about whether the file's content changed.
    #[serde(default, deserialize_with = "or_default")]
    pub collapsed: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub too_large: bool,
}

/// What `/changes`, the older and unpaginated form of `/diffs`, answers.
#[derive(Debug, Deserialize)]
pub(super) struct ChangesReply {
    #[serde(default, deserialize_with = "or_default")]
    pub changes: Vec<DiffEntry>,
    /// GitLab stopped listing files because there were too many.
    #[serde(default, deserialize_with = "or_default")]
    pub overflow: bool,
}

/// One entry of a directory listing at a commit.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct TreeEntry {
    /// The entry's object id: a blob's, or for a submodule the commit it
    /// names.
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub name: String,
    /// `tree`, `blob` or `commit`.
    #[serde(rename = "type", default, deserialize_with = "or_default")]
    pub kind: String,
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CommitItem {
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub parent_ids: Vec<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub author_name: Option<String>,
    #[serde(default)]
    pub author_email: Option<String>,
    #[serde(default)]
    pub authored_date: Option<String>,
}

/// A conversation: one note on its own, or a thread of notes.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Discussion {
    pub id: String,
    /// A note that stands alone, not a thread somebody can reply to.
    #[serde(default, deserialize_with = "or_default")]
    pub individual_note: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Note {
    pub id: u64,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// GitLab's own record of an event (a push, a state change, an approval).
    #[serde(default, deserialize_with = "or_default")]
    pub system: bool,
    /// Where the note sits in the diff; `null` for a note that isn't on code.
    #[serde(default)]
    pub position: Option<NotePosition>,
    #[serde(default, deserialize_with = "or_default")]
    pub resolvable: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub resolved: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct NotePosition {
    /// The commit the note was made on.
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub old_path: Option<String>,
    #[serde(default)]
    pub new_path: Option<String>,
    /// `text`, `image` or `file`.
    #[serde(default)]
    pub position_type: Option<String>,
    #[serde(default)]
    pub old_line: Option<u32>,
    #[serde(default)]
    pub new_line: Option<u32>,
    #[serde(default)]
    pub line_range: Option<LineRange>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct LineRange {
    #[serde(default)]
    pub start: Option<RangeEnd>,
    #[serde(default)]
    pub end: Option<RangeEnd>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RangeEnd {
    #[serde(default)]
    pub old_line: Option<u32>,
    #[serde(default)]
    pub new_line: Option<u32>,
}

/// What creating or listing a draft note answers with.
#[derive(Debug, Deserialize)]
pub(super) struct DraftNote {
    pub id: u64,
    /// What the draft says, where Lattice's hidden marks are looked for.
    #[serde(default, deserialize_with = "or_default")]
    pub note: String,
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
