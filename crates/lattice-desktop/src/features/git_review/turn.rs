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

use super::binding_repository;
use super::notes::{self, one_line, NAME_CHARS};
use super::prompt::{
    self, CommitLabel, DiscussionNote, Ends, FilterNote, Focus, FocusBody, Header, Sections,
};
use super::references::ReviewNames;
use super::repository::{self, ReviewRecord, SnapshotRecord};
use super::service::{blocking, GitReviewService};
use super::session::ReviewSession;
use super::tools;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::{
    DiscussionStateDto, FileChangeDto, FileChangeListDto, FileSideDto, GitReviewFocusDto,
};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::git_repository::CommitRange;
use lattice_core::application::ports::turn_source::{
    SourcePassage, TurnSourcePolicy, TurnSourcePort,
};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{Markers, Place};
use lattice_core::application::services::tool_handles::{
    RevisionFile, RevisionFileRef, RevisionSide,
};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{
    ChangeKind, CommitId, ComparisonSpec, DiffOptions, HeadKind, HeadState, LineSpan, RepoPath,
    Side, SnapshotId,
};
use lattice_core::shared::{AppError, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tracing::{debug, warn};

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

    /// The review block, within `budget` characters.
    async fn review_block(&self, budget: usize, tools_offered: bool) -> Result<String> {
        let sections = self.sections(tools_offered).await?;
        Ok(prompt::render(&sections, budget))
    }

    async fn sections(&self, tools_offered: bool) -> Result<Sections> {
        let everything = self
            .service
            .files(&self.review.id, &self.snapshot.id, &Filter::default())
            .await?;
        let page_filter = self.focus.as_ref().and_then(|focus| focus.filter.as_ref());
        let filtered = match page_filter {
            Some(filter) => Some(
                self.service
                    .files(&self.review.id, &self.snapshot.id, filter)
                    .await?,
            ),
            None => None,
        };
        let shown = filtered.as_ref().unwrap_or(&everything);
        let ends = self.ends().await;
        let header = Header {
            title: self.review.title.clone(),
            repository: self.repository_name(),
            ends,
            files: everything.total,
            added: counted(&everything, |file| file.added),
            removed: counted(&everything, |file| file.removed),
            stats_pending: everything.files.iter().any(pending_stats),
            truncated: everything.truncated,
            round: self.snapshot.sequence,
            since: self.since(&everything).await,
            filter: filtered.as_ref().map(|list| FilterNote {
                shown: u32::try_from(list.files.len()).unwrap_or(u32::MAX),
                hidden: prompt::hidden_counts(&list.hidden_by),
            }),
        };
        let working_tree = match (&self.inner, self.snapshot.head_kind) {
            (Some(_), HeadKind::Commit | HeadKind::Index) => self
                .checked_out()
                .await
                .map(|checked_out| prompt::working_tree_note(&checked_out)),
            _ => None,
        };
        // A linked review's block also names the request and quotes its
        // description (design §11.11).
        let header_text = match self.service.change_request_block(&self.review).await {
            Ok(Some(request)) => format!("{}\n{request}", header.text()),
            Ok(None) => header.text(),
            Err(error) => {
                debug!(%error, "Could not read the change request for the review block");
                header.text()
            }
        };
        Ok(Sections {
            header: header_text,
            working_tree,
            files: shown.files.iter().map(prompt::file_line).collect(),
            focus: self.focus_section(&everything).await,
            discussions: self.open_discussions().await?,
            named: self.named_versions(),
            folder_tools: self.inner.is_some(),
            tools_offered,
            history_tools: self.has_repository(),
        })
    }

    /// Whether the review has a repository to read history from: not a
    /// change request reviewed without a clone.
    fn has_repository(&self) -> bool {
        self.session.root().is_some()
    }

    /// The name of the folder the repository is in.
    fn repository_name(&self) -> String {
        Path::new(self.review.root.as_deref().unwrap_or_default())
            .file_name()
            .map_or_else(
                || "the repository".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            )
    }

    /// What the comparison resolved to: the commits at its two ends and how
    /// many lie between. What cannot be read is left out of the sentence.
    async fn ends(&self) -> Ends {
        let default_branch = match self.review.root.as_deref() {
            Some(root) => self
                .service
                .settings(root)
                .await
                .ok()
                .and_then(|settings| settings.default_base)
                .map(|base| base.as_str().to_owned()),
            None => None,
        };
        let asked = self.review.comparison.clone();
        // No repository, no subjects or counts to read: the ends are the
        // commits the round names, and nothing is spent looking.
        if !self.has_repository() {
            let bare = |id: &CommitId| CommitLabel {
                id: id.clone(),
                subject: None,
            };
            return Ends {
                asked,
                default_branch,
                base: self.snapshot.base_commit.as_ref().map(bare),
                head: (self.snapshot.head_kind == HeadKind::Commit)
                    .then(|| self.snapshot.head_commit.as_ref().map(bare))
                    .flatten(),
                commits: None,
            };
        }
        let session = Arc::clone(&self.session);
        let snapshot = self.snapshot.clone();
        let read = blocking(move || {
            let repository = session.git()?;
            let label = |id: &CommitId| CommitLabel {
                id: id.clone(),
                subject: repository
                    .commit(id)
                    .ok()
                    .map(|detail| detail.summary.subject),
            };
            let base = snapshot.base_commit.as_ref().map(label);
            let head = (snapshot.head_kind == HeadKind::Commit)
                .then(|| snapshot.head_commit.as_ref().map(label))
                .flatten();
            let commits = match (&snapshot.base_commit, &head) {
                (Some(base), Some(head)) => repository
                    .commits(
                        &CommitRange {
                            head: head.id.clone(),
                            exclude: vec![base.clone()],
                        },
                        None,
                        1_000,
                    )
                    .ok()
                    .map(|found| u32::try_from(found.len()).unwrap_or(u32::MAX)),
                _ => None,
            };
            let detected = session
                .describe()
                .ok()
                .and_then(|described| described.default_branch)
                .map(|name| name.short().to_owned());
            Ok((base, head, commits, detected))
        })
        .await;
        let (base, head, commits, detected) = read.unwrap_or_else(|error| {
            debug!(%error, "Could not read the commits the review compares");
            (None, None, None, None)
        });
        Ends {
            asked,
            default_branch: default_branch.or(detected),
            base,
            head,
            commits,
        }
    }

    /// How many files changed since the round before, when there was one.
    async fn since(&self, now: &FileChangeListDto) -> Option<(u32, u32)> {
        let before = self
            .snapshot
            .sequence
            .checked_sub(1)
            .filter(|round| *round > 0)?;
        let earlier =
            binding_repository::round_versions(&self.service.database, &self.review.id, before)
                .await
                .inspect_err(|error| debug!(%error, "Could not read the round before"))
                .ok()
                .flatten()?;
        Some((before, files_changed_since(&earlier, &now.files)))
    }

    /// Where the folder's files are, in a few words, for the working-tree note.
    async fn checked_out(&self) -> Option<String> {
        self.session.root()?;
        let session = Arc::clone(&self.session);
        let head = blocking(move || session.git()?.head()).await.ok()?;
        Some(match head {
            HeadState::Branch { name, .. } => format!(
                "where `{}` is checked out",
                one_line(name.short(), NAME_CHARS)
            ),
            HeadState::Detached { commit } => {
                format!("where HEAD is detached at `{}`", commit.short())
            }
            HeadState::Unborn { .. } => "where no commit is checked out yet".to_owned(),
        })
    }

    /// The file in focus as its diff, when the page focused one that the
    /// round still holds.
    async fn focus_section(&self, round: &FileChangeListDto) -> Option<Focus> {
        let file = self.focus.as_ref()?.file.as_ref()?;
        let listed = round
            .files
            .iter()
            .find(|candidate| candidate.path == file.path.as_str())?;
        let diff = self
            .service
            .file_diff(
                &self.review.id,
                &self.snapshot.id,
                &file.path,
                DiffOptions::default(),
                false,
            )
            .await
            .inspect_err(|error| debug!(%error, "Could not read the focused file's diff"))
            .ok()?;
        let name = |side: Side, present: bool| -> Option<String> {
            present
                .then(|| {
                    self.names
                        .version(&ReviewNames::in_round(&self.snapshot.id, side, &file.path))
                        .inspect_err(|error| debug!(%error, "Could not name a version"))
                        .ok()
                })
                .flatten()
        };
        let body = match [&diff.base, &diff.head]
            .into_iter()
            .flatten()
            .find(|side| side.text.is_none())
        {
            Some(side) => FocusBody::NoText(why_no_text(listed, side)),
            None => FocusBody::Diff {
                base: diff
                    .base
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                head: diff
                    .head
                    .as_ref()
                    .and_then(|side| side.text.clone())
                    .unwrap_or_default(),
                changes: diff.diff.changes.clone(),
            },
        };
        Some(Focus {
            path: file.path.clone(),
            base: name(Side::Base, diff.base.is_some()),
            head: name(Side::Head, diff.head.is_some()),
            side: file.side,
            selection: file.selection,
            body,
        })
    }

    /// The open discussions the model should see: those in the focused file
    /// and the columns on screen, or all of them when the page said neither.
    async fn open_discussions(&self) -> Result<Vec<DiscussionNote>> {
        let all = self.service.discussions(&self.review.id, None).await?;
        let focused = self
            .focus
            .as_ref()
            .and_then(|focus| focus.file.as_ref())
            .map(|file| file.path.as_str().to_owned());
        let visible: BTreeSet<&str> = self
            .focus
            .as_ref()
            .map(|focus| focus.visible.iter().map(RepoPath::as_str).collect())
            .unwrap_or_default();
        let scoped = focused.is_some() || !visible.is_empty();
        let mut open: Vec<_> = all
            .iter()
            .filter(|discussion| discussion.state == DiscussionStateDto::Open)
            .filter(|discussion| {
                !scoped
                    || focused.as_deref() == Some(discussion.anchor.path.as_str())
                    || visible.contains(discussion.anchor.path.as_str())
            })
            .collect();
        // The focused file's first, then in file order.
        open.sort_by(|a, b| {
            let rank = |path: &str| usize::from(focused.as_deref() != Some(path));
            (rank(&a.anchor.path), &a.anchor.path, a.anchor.start_line).cmp(&(
                rank(&b.anchor.path),
                &b.anchor.path,
                b.anchor.start_line,
            ))
        });
        open.into_iter()
            .map(|discussion| notes::note(&self.names, &self.snapshot.id, discussion))
            .collect()
    }

    /// The versions this conversation has named, newest first.
    fn named_versions(&self) -> Vec<String> {
        let mut held = self.names.held_versions();
        held.reverse();
        held.into_iter()
            .take(NAMED_LISTED)
            .map(|(name, version)| version_line(&name, &version, &self.snapshot.id))
            .collect()
    }
}

/// The session of a review's repository, when it can be had: the folder is
/// still there and still a repository.
async fn open_session(
    service: &Arc<GitReviewService>,
    review: &ReviewRecord,
) -> Option<Arc<ReviewSession>> {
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

/// Lines added or removed over the files that are not generated, as the
/// review's summary counts them.
fn counted(list: &FileChangeListDto, of: impl Fn(&FileChangeDto) -> Option<u32>) -> u32 {
    list.files
        .iter()
        .filter(|file| file.generated.is_none())
        .filter_map(of)
        .fold(0u32, |total, lines| total.saturating_add(lines))
}

/// Whether a file's lines are still to be counted.
fn pending_stats(file: &FileChangeDto) -> bool {
    file.added.is_none()
        && !file.binary
        && file.generated.is_none()
        && ChangeKind::from(file.status) != ChangeKind::Submodule
}

/// How many paths differ between an earlier round's files (each as its path
/// and its head blob) and these: a file added, left out, or whose head
/// version is another.
fn files_changed_since(earlier: &[(String, Option<String>)], now: &[FileChangeDto]) -> u32 {
    let before: BTreeSet<(&str, Option<&str>)> = earlier
        .iter()
        .map(|(path, blob)| (path.as_str(), blob.as_deref()))
        .collect();
    let after: BTreeSet<(&str, Option<&str>)> = now
        .iter()
        .map(|file| (file.path.as_str(), file.new_blob.as_deref()))
        .collect();
    let differing: BTreeSet<&str> = before
        .symmetric_difference(&after)
        .map(|(path, _)| *path)
        .collect();
    u32::try_from(differing.len()).unwrap_or(u32::MAX)
}

/// Why the focused file has no diff to show, in a few words.
fn why_no_text(file: &FileChangeDto, side: &FileSideDto) -> String {
    let what = if side.binary {
        "binary"
    } else if side.too_large {
        "too large to read here"
    } else {
        "not text"
    };
    let lfs = if side.lfs {
        "; Git LFS tracks it, so only a pointer is here"
    } else {
        ""
    };
    format!(
        "{} is {what}{lfs}, so there is no text diff",
        one_line(&file.path, NAME_CHARS)
    )
}

/// A version of a file the conversation has named, as the list of names says
/// what it is.
fn version_line(name: &str, version: &RevisionFileRef, latest: &SnapshotId) -> String {
    match version {
        RevisionFileRef::InSnapshot {
            snapshot_id,
            side,
            path,
        } => {
            let side = match side {
                RevisionSide::Base => "base",
                RevisionSide::Head => "head",
            };
            let round = if snapshot_id == latest.as_str() {
                "this round"
            } else {
                "an earlier round"
            };
            format!(
                "{name} {}, {side} version, {round}",
                one_line(path, NAME_CHARS)
            )
        }
        RevisionFileRef::AtCommit { commit, path } => {
            format!(
                "{name} {} at commit {}",
                one_line(path, NAME_CHARS),
                commit.get(..7).unwrap_or(commit)
            )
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
