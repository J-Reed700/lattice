//! The review a conversation is bound to, opened for one turn (design §10.2).
//!
//! `ReviewTurn` is the chat's source for a conversation bound to a review. It
//! decorates the folder's turn rather than replacing it: tools, markers and
//! the context block are the union of the two, and the policy is the review's
//! own. The folder's turn is handed in by the composition root, so Review
//! names no other feature and the folder's own code does not change.
//!
//! What a turn needs from the review is read when it opens: the review, its
//! latest round and the repository. A review whose folder is gone, or that
//! was deleted, gives no turn at all, and the conversation runs as the
//! folder's thread or a plain chat, as an Explorer thread does when its
//! folder has gone.

mod block;

#[cfg(test)]
use block::{counted, files_changed_since, pending_stats, version_line};
#[cfg(test)]
use lattice_core::application::contracts::git_review::{FileChangeDto, FileChangeListDto};
#[cfg(test)]
use lattice_core::application::services::tool_handles::{RevisionFileRef, RevisionSide};

use super::binding_repository;
use super::kept::KeptTexts;
use super::prompt;
use super::references::ReviewNames;
use super::repository::{self, ReviewRecord, SnapshotRecord};
use super::service::GitReviewService;
use super::session::ReviewSession;
use super::tools;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::GitReviewFocusDto;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::turn_source::{
    SourcePassage, TurnSourcePolicy, TurnSourcePort,
};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{Markers, Place};
use lattice_core::application::services::tool_handles::RevisionFile;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{ComparisonSpec, LineSpan, RepoPath, Side, SnapshotId};
use lattice_core::shared::{AppError, Result};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tracing::warn;

/// The versions the block lists as already named.
const NAMED_LISTED: usize = 30;

/// The columns on screen the turn reads at most, however many the page sends.
const VISIBLE_PATHS_MOST: usize = 50;

/// What the page sent about itself, as far as it still holds: the focused
/// file with the side and lines selected, the columns on screen, and the
/// page's filter.
struct PageFocus {
    file: Option<FocusedFile>,
    visible: Vec<RepoPath>,
    filter: Option<Filter>,
}

struct FocusedFile {
    path: RepoPath,
    side: Side,
    selection: Option<LineSpan>,
}

impl PageFocus {
    /// `None` when the page was showing another review or another round than
    /// the latest, which the turn does not read. A part that cannot be read
    /// (a path that is not one, lines that are not a span) is left out.
    fn read(dto: &GitReviewFocusDto, review: &str, latest: &SnapshotId) -> Option<Self> {
        if dto.review_id != review || dto.snapshot_id != latest.as_str() {
            return None;
        }
        let file = dto
            .path
            .as_deref()
            .and_then(|path| RepoPath::parse(path).ok())
            .map(|path| FocusedFile {
                path,
                side: dto.side.map_or(Side::Head, Side::from),
                selection: dto
                    .selection
                    .and_then(|span| LineSpan::new(span.start, span.count).ok())
                    .filter(|span| !span.is_empty()),
            });
        Some(Self {
            file,
            visible: dto
                .visible_paths
                .iter()
                .filter_map(|path| RepoPath::parse(path).ok())
                .take(VISIBLE_PATHS_MOST)
                .collect(),
            filter: dto
                .filter
                .clone()
                .and_then(|filter| Filter::try_from(filter).ok())
                .filter(|filter| !filter.is_empty()),
        })
    }
}

/// The review a conversation is bound to, opened for one turn.
pub struct ReviewTurn {
    pub(super) service: Arc<GitReviewService>,
    pub(super) conversation_id: String,
    pub(super) review: ReviewRecord,
    /// The latest round when the turn opened; what the block and the tools
    /// read, so a round made mid-turn does not change what the model sees.
    pub(super) snapshot: SnapshotRecord,
    pub(super) session: Arc<ReviewSession>,
    pub(super) names: ReviewNames,
    /// How many drafts this turn has written, `propose_comment` and
    /// `reply_to_discussion` together: a turn writes only so many.
    pub(super) drafted: AtomicUsize,
    focus: Option<PageFocus>,
    /// The folder's turn, when the folder is on disk.
    inner: Option<Arc<dyn TurnSourcePort>>,
}

impl std::fmt::Debug for ReviewTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewTurn")
            .field("conversation_id", &self.conversation_id)
            .field("review", &self.review.id)
            .field("round", &self.snapshot.sequence)
            .field("folder", &self.inner.is_some())
            .finish()
    }
}

impl ReviewTurn {
    /// `None` for a conversation bound to no review. A review whose folder
    /// has gone, is no longer a repository, or that is gone itself also gives
    /// `None`: the turn then runs as the folder's thread or a plain chat
    /// rather than failing, and the page is where the user finds out. A
    /// binding that cannot be read from the database is an error.
    pub async fn resolve(
        service: &Arc<GitReviewService>,
        conversation_id: &str,
        focus: Option<&GitReviewFocusDto>,
        names: Arc<TurnNames>,
        inner: Option<Arc<dyn TurnSourcePort>>,
    ) -> Result<Option<Self>> {
        let Some(review_id) =
            binding_repository::conversation_review(&service.database, conversation_id).await?
        else {
            return Ok(None);
        };
        let Some((review, snapshot)) =
            repository::review_with_latest(&service.database, &review_id).await?
        else {
            warn!(review = %review_id, "A conversation names a review that is gone; the turn runs without it");
            return Ok(None);
        };
        let Some(session) = open_session(service, &review).await else {
            return Ok(None);
        };
        let focus =
            focus.and_then(|focus| PageFocus::read(focus, review_id.as_str(), &snapshot.id));
        Ok(Some(Self {
            service: Arc::clone(service),
            conversation_id: conversation_id.to_owned(),
            review,
            snapshot,
            session,
            names: ReviewNames::new(names),
            drafted: AtomicUsize::new(0),
            focus,
            inner,
        }))
    }

    /// Whether the review has a repository to read history from: not a
    /// change request reviewed without a clone.
    pub(self) fn has_repository(&self) -> bool {
        self.session.root().is_some()
    }
}

/// The session of a review's repository, when it can be had: the folder is
/// still there and still a repository. Non-Git reviews use a kept-only session
/// so chat tools read directly from `kept_blobs` without requiring Git.
async fn open_session(
    service: &Arc<GitReviewService>,
    review: &ReviewRecord,
) -> Option<Arc<ReviewSession>> {
    if !review.comparison.is_git() {
        return Some(Arc::new(service.kept_only_session(KeptTexts::default())));
    }
    let Some(root) = review.root.as_deref() else {
        // A change request reviewed without a clone is read through its host.
        if matches!(review.comparison, ComparisonSpec::ChangeRequest(_)) {
            return match service.session_for(review).await {
                Ok(session) => Some(session),
                Err(error) => {
                    warn!(%error, "A review's code host can't be reached; the turn runs without it");
                    None
                }
            };
        }
        warn!(review = %review.id, "A review has no folder on disk; the turn runs without it");
        return None;
    };
    // A session opened before the folder went is still kept; the folder is
    // what says whether the review can be read now.
    if !Path::new(root).is_dir() {
        warn!(
            root,
            "A review's folder is gone; the turn runs without the review"
        );
        return None;
    }
    match service.session_for(review).await {
        Ok(session) => Some(session),
        Err(error) => {
            warn!(%error, root, "A review's repository cannot be opened; the turn runs without it");
            None
        }
    }
}

#[async_trait]
impl TurnSourcePort for ReviewTurn {
    fn policy(&self) -> TurnSourcePolicy {
        prompt::REVIEW_POLICY
    }

    fn owns_tool(&self, tool: &str) -> bool {
        tools::is_review_tool(tool)
            || self
                .inner
                .as_ref()
                .is_some_and(|inner| inner.owns_tool(tool))
    }

    fn reads_only(&self, tool: &str) -> bool {
        if tools::is_review_tool(tool) {
            return tools::only_reads(tool);
        }
        self.inner
            .as_ref()
            .is_some_and(|inner| inner.reads_only(tool))
    }

    fn activity_label(&self, tool: &str, arguments: &Value) -> String {
        if tools::is_review_tool(tool) {
            return tools::activity_label(tool, arguments);
        }
        match &self.inner {
            Some(inner) => inner.activity_label(tool, arguments),
            None => format!("Running {tool}"),
        }
    }

    fn add_tools(&self, turn_tools: &mut Vec<ToolDefinition>) {
        if let Some(inner) = &self.inner {
            inner.add_tools(turn_tools);
        }
        let linked = matches!(self.review.comparison, ComparisonSpec::ChangeRequest(_))
            .then(tools::change_request_definition);
        for definition in tools::definitions(self.has_repository())
            .into_iter()
            .chain(linked)
        {
            if !turn_tools.iter().any(|tool| tool.name == definition.name) {
                turn_tools.push(definition);
            }
        }
    }

    async fn context_block(
        &self,
        max_chars: usize,
        tools_offered: bool,
        question: Option<&str>,
    ) -> Result<String> {
        // With the folder's block to follow, the review keeps most of the room
        // and the folder's gets the rest; alone, the review has all of it.
        let share = match &self.inner {
            Some(_) => max_chars.saturating_mul(prompt::BLOCK_SHARE_PERCENT) / 100,
            None => max_chars,
        };
        let block = self.review_block(share, tools_offered).await?;
        let folder = match &self.inner {
            Some(inner) => {
                inner
                    .context_block(
                        max_chars.saturating_sub(block.len() + prompt::FOLDER_NOTE.len() + 2),
                        tools_offered,
                        question,
                    )
                    .await?
            }
            None => String::new(),
        };
        // The names both blocks gave are kept together, in one write.
        self.names.keep().await?;
        Ok(if folder.is_empty() {
            block
        } else {
            format!("{block}\n\n{}\n{folder}", prompt::FOLDER_NOTE)
        })
    }

    async fn passages(&self, question: &str, max_chars: usize) -> Result<Vec<SourcePassage>> {
        match &self.inner {
            Some(inner) => inner.passages(question, max_chars).await,
            None => Ok(Vec::new()),
        }
    }

    fn reply_markers(&self, markers: Markers) -> Markers {
        let markers = match &self.inner {
            Some(inner) => inner.reply_markers(markers),
            None => markers,
        };
        markers.of_lines::<RevisionFile>(Place::Inline)
    }

    /// A reply saved before references pointed at what the folder held; the
    /// review has no old grammar of its own.
    fn old_references(&self, reply: String) -> Result<String> {
        match &self.inner {
            Some(inner) => inner.old_references(reply),
            None => Ok(reply),
        }
    }

    fn read_freshness(&self, tool: &str, arguments: &Value) -> Option<String> {
        if tools::is_review_tool(tool) {
            return None;
        }
        self.inner
            .as_ref()
            .and_then(|inner| inner.read_freshness(tool, arguments))
    }

    async fn execute_tool(&self, call: FunctionCall, max_chars: usize) -> Result<FunctionResult> {
        if tools::is_review_tool(&call.name) {
            return self.run_tool(call, max_chars).await;
        }
        match &self.inner {
            Some(inner) => inner.execute_tool(call, max_chars).await,
            None => Ok(FunctionResult::error(
                "review_error",
                AppError::InvalidInput(format!("There is no tool named {}.", call.name))
                    .to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests;
