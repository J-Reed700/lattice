//! The Review service: what the commands ask of the feature (design §5.3).
//!
//! It orchestrates. A rule (which comparisons are valid, how an anchor moves,
//! what a filter hides) is the domain's; git is the repository port's;
//! persistence is `repository`'s. This holds the one thing every use case
//! shares, the opened repositories, and the use cases that need nothing
//! more: opening a repository, listing refs and commits, reading, renaming,
//! finishing and deleting reviews. Rounds are in `snapshots`, file lists and
//! presets in `filters`, diffs and marks in `diffs`, discussions in
//! `discussions`, the comparison of two rounds in `interdiff` and the watch
//! on a repository in `watcher`.
//!
//! Git work is synchronous and runs on the blocking pool, as Explorer's
//! filesystem work does; the service never holds a database unit of work
//! across it.

mod facades;

pub use facades::{
    DiffsFacade, DiscussionsFacade, FiltersFacade, ForgeFacade, ForgePublishFacade, HandoffFacade,
    LensesFacade, PassFacade, SnapshotsFacade, WatcherFacade,
};

use super::diff_cache::DiffCache;
use super::errors::{no_folder, review_not_found};
use super::events::{NoEvents, ReviewEvents};
use super::forge::{ForgeHub, RemoteVersions};
use super::kept::{KeptLimits, KeptTexts};
use super::pass::PassSlot;
use super::repository::{
    self, RepositorySettings, ReviewRecord, ReviewSummary, SavedReviewLensRecord, SnapshotRecord,
};
use super::session::ReviewSession;
use super::watcher::Watches;
use lattice_core::application::contracts::git_review::{
    CommitSummaryDto, GitRepositoryDto, GitReviewDto, GitReviewSummaryDto, HeadStateDto,
    RefSummaryDto, ReviewLensDto, ReviewSourceKindDto, ReviewStateDto, SaveReviewLensInputDto,
    SavedReviewLensDto, SnapshotDto, StalenessDto,
};
use lattice_core::application::ports::credentials_port::CredentialsPort;
use lattice_core::application::ports::forge::ForgeRegistryFactory;
use lattice_core::application::ports::git_repository::{
    CommitRange, GitOpenerPort, RefFilter, RefKind,
};
use lattice_core::application::ports::review_document::ReviewDocumentPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::{
    CommitId, ComparisonSpec, DomainResult, RepoPath, RevSpec, ReviewId, ReviewLens, ReviewLensId,
    ReviewState,
};
use lattice_core::shared::fs::CanonicalRoot;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use lru::LruCache;
use parking_lot::{Mutex, RwLock};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Opened repositories kept at once. A repository's handle holds file
/// handles and caches; a person reviews a few repositories at a time.
const MAX_SESSIONS: usize = 8;

/// The longest review title, in characters.
pub(super) const MAX_TITLE_CHARS: usize = 200;

/// Refs a picker lists by default, and the most it can ask for.
const DEFAULT_REF_LIMIT: u32 = 200;
const MAX_REF_LIMIT: u32 = 1_000;

/// Commits a picker lists by default, and the most it can ask for.
const DEFAULT_COMMIT_LIMIT: u32 = 100;
const MAX_COMMIT_LIMIT: u32 = 500;

/// Wall-clock time a new round spends computing line stats before it lists
/// the rest without them (design §6.8).
pub const STATS_BUDGET: Duration = Duration::from_secs(3);

/// Unix milliseconds. A function, so tests can fix it.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// What deleting a review needs from the conversations bound to it. A
/// conversation is built on the chat, which Review does not name, so Review
/// names this port instead and the composition root binds it to the app's
/// conversation delete.
#[async_trait::async_trait]
pub trait ReviewThreads: Send + Sync {
    /// Deletes a conversation with its in-flight turn, messages and
    /// attachments.
    async fn delete_thread(&self, conversation_id: &str) -> Result<()>;
}

pub struct GitReviewService {
    pub(super) database: Database,
    opener: Arc<dyn GitOpenerPort>,
    diff: Arc<dyn TextDiffPort>,
    cache: Arc<DiffCache>,
    sessions: Mutex<LruCache<CanonicalRoot, Arc<ReviewSession>>>,
    clock: Clock,
    pub(super) stats_budget: Duration,
    events: RwLock<Arc<dyn ReviewEvents>>,
    /// The reviews a window has open and is watching (`watcher`).
    pub(super) watches: Watches,
    /// What a round keeps of the files git does not hold (`kept`).
    pub(super) kept_limits: KeptLimits,
    /// The background pass of "Review with AI" (`pass`), once the app has
    /// handed the service its job runtime and a model.
    pub(super) pass: PassSlot,
    /// The code hosts and the registry built from them (`forge`), once the
    /// composition root has handed the service its factory.
    pub(super) forge: RwLock<Option<Arc<ForgeHub>>>,
    /// Document and disk-file reader for non-Git review sources, set by the
    /// composition root via [`Self::set_documents`].
    documents: RwLock<Option<Arc<dyn ReviewDocumentPort>>>,
}

impl GitReviewService {
    pub fn new(
        database: Database,
        opener: Arc<dyn GitOpenerPort>,
        diff: Arc<dyn TextDiffPort>,
    ) -> Self {
        Self {
            database,
            opener,
            diff,
            cache: Arc::new(DiffCache::new(DiffCache::DEFAULT_CAPACITY)),
            sessions: Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_SESSIONS).unwrap_or(NonZeroUsize::MIN),
            )),
            clock: Arc::new(|| chrono::Utc::now().timestamp_millis()),
            stats_budget: STATS_BUDGET,
            events: RwLock::new(Arc::new(NoEvents)),
            watches: Watches::default(),
            kept_limits: KeptLimits::default(),
            pass: PassSlot::default(),
            forge: RwLock::new(None),
            documents: RwLock::new(None),
        }
    }

    /// Announces what changes in a review through `events`.
    pub fn with_events(self, events: Arc<dyn ReviewEvents>) -> Self {
        self.set_events(events);
        self
    }

    /// Sets where changes are announced, for a service built before the app
    /// had a way to emit (the composition root builds it first).
    pub fn set_events(&self, events: Arc<dyn ReviewEvents>) {
        *self.events.write() = events;
    }

    pub(super) fn events(&self) -> Arc<dyn ReviewEvents> {
        Arc::clone(&self.events.read())
    }

    /// Hands the service the code hosts: how to build a registry of them, and
    /// the keychain their tokens are kept in. Set once, by the composition
    /// root; reviews of change requests need it.
    pub fn set_forge(
        &self,
        factory: Arc<dyn ForgeRegistryFactory>,
        credentials: Arc<dyn CredentialsPort>,
    ) {
        *self.forge.write() = Some(Arc::new(ForgeHub::new(factory, credentials)));
    }

    /// Hands the service its document reader for non-Git review sources
    /// (single documents, document comparisons, and Git-less folders).
    pub fn set_documents(&self, documents: Arc<dyn ReviewDocumentPort>) {
        *self.documents.write() = Some(documents);
    }

    /// Builder-style variant of [`Self::set_documents`].
    #[cfg(test)]
    pub fn with_documents(self, documents: Arc<dyn ReviewDocumentPort>) -> Self {
        self.set_documents(documents);
        self
    }

    pub(super) fn documents_port(&self) -> Result<Arc<dyn ReviewDocumentPort>> {
        self.documents
            .read()
            .as_ref()
            .map(Arc::clone)
            .ok_or_else(|| {
                AppError::InvalidState(
                    "Document reading is not available for this review service.".to_owned(),
                )
            })
    }

    pub(super) fn diff_port(&self) -> &Arc<dyn TextDiffPort> {
        &self.diff
    }

    /// A session with no repository, which reads through `remote` alone.
    pub(super) fn remote_only_session(&self, remote: Arc<dyn RemoteVersions>) -> ReviewSession {
        ReviewSession::remote_only(Arc::clone(&self.diff), Arc::clone(&self.cache), remote)
    }

    /// A session with no repository and no remote, backed solely by `kept`
    /// texts (for non-Git document and folder reviews).
    pub(super) fn kept_only_session(&self, kept: KeptTexts) -> ReviewSession {
        ReviewSession::kept_only(Arc::clone(&self.diff), Arc::clone(&self.cache), kept)
    }

    #[cfg(test)]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(test)]
    pub fn with_stats_budget(mut self, budget: Duration) -> Self {
        self.stats_budget = budget;
        self
    }

    pub(super) fn now(&self) -> i64 {
        (self.clock)()
    }

    /// Opens the repository containing `path`, afresh: a handle kept from an
    /// earlier look is replaced, so what the user opens is what is on disk.
    async fn open_session(&self, path: &str) -> Result<Arc<ReviewSession>> {
        let folder = PathBuf::from(path.trim());
        if !folder.is_absolute() {
            return Err(AppError::InvalidInput(
                "Choose a folder by its full path.".to_owned(),
            ));
        }
        let (opener, diff, cache) = (
            Arc::clone(&self.opener),
            Arc::clone(&self.diff),
            Arc::clone(&self.cache),
        );
        let session = blocking(move || ReviewSession::open(opener.as_ref(), &folder, diff, cache))
            .await
            .map(Arc::new)?;
        self.sessions
            .lock()
            .put(folder_key(&session)?, Arc::clone(&session));
        Ok(session)
    }

    /// The repository at `root`, opened once and kept.
    pub(super) async fn session(&self, root: &str) -> Result<Arc<ReviewSession>> {
        if let Some(session) = self.sessions.lock().get(root) {
            return Ok(Arc::clone(session));
        }
        self.open_session(root).await
    }

    /// The repository a review was made in. A review of a change request reads
    /// through its host too, for what the repository doesn't have.
    pub(super) async fn session_for(&self, review: &ReviewRecord) -> Result<Arc<ReviewSession>> {
        if let ComparisonSpec::ChangeRequest(request) = &review.comparison {
            return self.change_request_session(review, request).await;
        }
        let Some(root) = review.root.as_deref() else {
            return Err(no_folder());
        };
        self.session(root).await
    }

    /// The root a repository's reviews and presets are kept under: that of the
    /// repository containing `path`, as the opener names it. A folder inside
    /// the repository, or one reached by another spelling of the same place
    /// (`/tmp` for `/private/tmp`), then finds what was saved under the root.
    /// A folder that can't be opened (gone, or no longer a repository) stays as
    /// given, so what was saved under it can still be listed.
    pub(super) async fn root_of(&self, path: &str) -> CanonicalRoot {
        match self
            .session(path)
            .await
            .and_then(|session| folder_key(&session))
        {
            Ok(root) => root,
            Err(error) => {
                tracing::debug!(%error, "A folder can't be opened, so it is used as it was given");
                CanonicalRoot::from_raw_fallback(path)
            }
        }
    }

    /// [`Self::root_of`] for a root that may be left out.
    pub(super) async fn optional_root_of(&self, path: Option<&str>) -> Option<CanonicalRoot> {
        match path {
            Some(path) => Some(self.root_of(path).await),
            None => None,
        }
    }

    /// What the repository's settings say, or nothing set.
    pub(super) async fn settings(&self, root: &CanonicalRoot) -> Result<RepositorySettings> {
        Ok(repository::read_settings(&self.database, root.as_str())
            .await?
            .unwrap_or_else(|| RepositorySettings::unset(root.as_str())))
    }

    pub async fn open_repository(&self, path: &str) -> Result<GitRepositoryDto> {
        let session = self.open_session(path).await?;
        let root = folder_key(&session)?;
        let settings = self.settings(&root).await?;
        let described = {
            let session = Arc::clone(&session);
            blocking(move || session.describe()).await?
        };
        let detected = described
            .default_branch
            .as_ref()
            .map(|name| name.short().to_owned());
        Ok(GitRepositoryDto {
            name: root.display_name(),
            root: root.into_string(),
            head: HeadStateDto::from(&described.head),
            default_branch: settings
                .default_base
                .as_ref()
                .map(|base| base.as_str().to_owned())
                .or_else(|| detected.clone()),
            detected_default_branch: detected,
            object_format: described.object_format.into(),
        })
    }

    /// Branches, remote branches and tags matching `query`, each counted
    /// against the default branch.
    pub async fn list_refs(
        &self,
        root: &str,
        query: Option<String>,
        limit: Option<u32>,
    ) -> Result<Vec<RefSummaryDto>> {
        let session = self.session(root).await?;
        let settings = self.settings(&folder_key(&session)?).await?;
        let limit = limit.unwrap_or(DEFAULT_REF_LIMIT).clamp(1, MAX_REF_LIMIT);
        blocking(move || {
            let filter = RefFilter {
                kinds: vec![RefKind::Local, RefKind::Remote, RefKind::Tag],
                query: query
                    .map(|query| query.trim().to_owned())
                    .filter(|query| !query.is_empty()),
                compare_with: session.default_commit(settings.default_base.as_ref()),
            };
            let refs = session.git()?.refs(&filter, limit as usize)?;
            Ok(refs.iter().map(RefSummaryDto::from).collect())
        })
        .await
    }

    /// Commits reachable from `head` and not from `exclude`, newest first;
    /// only those touching `path` when given.
    pub async fn list_commits(
        &self,
        root: &str,
        head: RevSpec,
        exclude: Option<RevSpec>,
        path: Option<RepoPath>,
        limit: Option<u32>,
    ) -> Result<Vec<CommitSummaryDto>> {
        let session = self.session(root).await?;
        let limit = limit
            .unwrap_or(DEFAULT_COMMIT_LIMIT)
            .clamp(1, MAX_COMMIT_LIMIT);
        blocking(move || {
            let repository = session.git()?;
            let range = CommitRange {
                head: repository.resolve(&head)?,
                exclude: exclude
                    .map(|exclude| repository.resolve(&exclude))
                    .transpose()?
                    .into_iter()
                    .collect(),
            };
            let commits = repository.commits(&range, path.as_ref(), limit as usize)?;
            Ok(commits.iter().map(CommitSummaryDto::from).collect())
        })
        .await
    }

    /// Reviews, most recently touched first; those of one repository when
    /// `root` is given.
    pub async fn list(&self, root: Option<&str>) -> Result<Vec<GitReviewSummaryDto>> {
        let root = self.optional_root_of(root).await;
        Ok(
            repository::list_reviews(&self.database, root.as_ref().map(CanonicalRoot::as_str))
                .await?
                .iter()
                .map(summary_dto)
                .collect(),
        )
    }

    /// The review with its latest round, and whether the repository has moved
    /// on from it.
    pub async fn get(&self, id: &ReviewId) -> Result<GitReviewDto> {
        let summary = repository::review_summary(&self.database, id)
            .await?
            .ok_or_else(review_not_found)?;
        let staleness = self
            .latest_staleness(&summary.review, &summary.snapshot)
            .await?;
        self.with_change_request(&summary, review_dto(&summary, staleness))
            .await
    }

    /// The review as it is stored, with `staleness` as the caller knows it.
    pub(super) async fn review_dto(
        &self,
        id: &ReviewId,
        staleness: StalenessDto,
    ) -> Result<GitReviewDto> {
        let summary = repository::review_summary(&self.database, id)
            .await?
            .ok_or_else(review_not_found)?;
        self.with_change_request(&summary, review_dto(&summary, staleness))
            .await
    }

    pub async fn rename(&self, id: &ReviewId, title: &str) -> Result<()> {
        let title = validated_title(title)?;
        repository::rename_review(&self.database, id, &title, self.now()).await
    }

    pub async fn set_state(&self, id: &ReviewId, state: ReviewState) -> Result<()> {
        repository::set_review_state(&self.database, id, state, self.now()).await
    }

    /// Updates the lens attached to `id` and returns the updated review.
    pub async fn set_lens(&self, id: &ReviewId, lens: ReviewLens) -> Result<GitReviewDto> {
        lens.validate()?;
        repository::update_review_lens(&self.database, id, &lens, self.now()).await?;
        self.get(id).await
    }

    /// Every saved reusable review lens, in display order.
    pub async fn list_lenses(&self) -> Result<Vec<SavedReviewLensDto>> {
        Ok(repository::list_lenses(&self.database)
            .await?
            .iter()
            .map(saved_lens_dto)
            .collect())
    }

    /// Creates or updates a saved reusable review lens.
    pub async fn save_lens(&self, input: SaveReviewLensInputDto) -> Result<SavedReviewLensDto> {
        let (name, lens) = input.to_domain_lens()?;
        let id = match input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(existing) => ReviewLensId::parse(existing)?,
            None => fresh_id(ReviewLensId::parse)?,
        };
        let rubric = lens.rubric.unwrap_or_default();
        let saved = repository::save_lens(
            &self.database,
            &id,
            &name,
            lens.kind,
            &rubric,
            input.position,
            self.now(),
        )
        .await?;
        Ok(saved_lens_dto(&saved))
    }

    /// Deletes a saved reusable review lens.
    pub async fn delete_lens(&self, id: &ReviewLensId) -> Result<()> {
        repository::delete_lens(&self.database, id).await
    }

    /// Reads a user-selected rubric file from disk (`.md`, `.txt`, `.docx`,
    /// `.pdf`, etc.) via [`ReviewDocumentPort`], refusing binary files and
    /// enforcing [`lattice_core::domain::git_review::MAX_LENS_RUBRIC_BYTES`].
    pub async fn read_rubric_file(&self, path: &str) -> Result<String> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Choose a rubric file to load.".to_owned(),
            ));
        }
        let documents = self.documents_port()?;
        let doc = documents
            .read_disk_file(std::path::Path::new(trimmed))
            .await?;
        if doc.binary {
            return Err(AppError::InvalidInput(
                "That file appears to be binary and cannot be used as a review rubric.".to_owned(),
            ));
        }
        let max_bytes = lattice_core::domain::git_review::MAX_LENS_RUBRIC_BYTES;
        if doc.text.len() > max_bytes {
            return Err(AppError::InvalidInput(format!(
                "Rubric file is too large ({} bytes; maximum is {} KiB).",
                doc.text.len(),
                max_bytes / 1024,
            )));
        }
        let content = doc.text.trim().to_owned();
        if content.is_empty() {
            return Err(AppError::InvalidInput(
                "That file contains no readable rubric text.".to_owned(),
            ));
        }
        Ok(content)
    }

    /// Deletes a review with its rounds, discussions and marks. Its
    /// conversations are deleted too when asked; otherwise they stay as
    /// ordinary threads of the folder.
    ///
    /// Not one unit of work, and it can't be: deleting a conversation cancels
    /// its turn, deletes its attachments and releases its pictures' files, and
    /// opens write units of its own, which the review's would block. So the
    /// conversations go first, one by one, and the review last: a failure
    /// partway leaves the review with the conversations that remain, and
    /// deleting again finishes the job.
    pub async fn delete(
        &self,
        threads: &dyn ReviewThreads,
        id: &ReviewId,
        with_conversations: bool,
    ) -> Result<()> {
        // A review deleted while it is being sent would lose what the host
        // answered; holding the turn also keeps a publication from starting.
        let hub = self.forge_hub().ok();
        let _turn = hub
            .as_deref()
            .map(|hub| hub.publishing().begin(id))
            .transpose()?;
        if with_conversations {
            for conversation in repository::review_conversations(&self.database, id).await? {
                threads.delete_thread(&conversation).await?;
            }
        }
        repository::delete_review(&self.database, id).await?;
        self.cancel_passes_of(id).await;
        // Nothing is left to watch, whichever windows still have it open.
        self.end_watch(id);
        Ok(())
    }
}

/// The key a repository's session is kept under: its canonical root.
pub(super) fn root_key(root: &Path) -> CanonicalRoot {
    CanonicalRoot::from_canonical_path(root)
}

/// The key of the repository `session` opened. A session made from a folder
/// always has one; a change request read without a clone has none.
pub(super) fn folder_key(session: &ReviewSession) -> Result<CanonicalRoot> {
    Ok(root_key(session.git()?.root()))
}

/// Runs git work on the blocking pool.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::InternalError(format!("A Review task failed: {error}")))?
}

/// A fresh id for a record, in the shape the domain's ids take.
pub(super) fn fresh_id<T>(parse: fn(&str) -> DomainResult<T>) -> Result<T> {
    Ok(parse(&uuid::Uuid::new_v4().to_string())?)
}

/// A title the user typed: trimmed, not empty, not longer than a title can
/// be.
pub(super) fn validated_title(title: &str) -> Result<String> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::InvalidInput("A review needs a title.".to_owned()));
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(AppError::InvalidInput(format!(
            "A review's title is limited to {MAX_TITLE_CHARS} characters."
        )));
    }
    Ok(title.to_owned())
}

pub(super) fn state_dto(state: ReviewState) -> ReviewStateDto {
    match state {
        ReviewState::Open => ReviewStateDto::Open,
        ReviewState::Done => ReviewStateDto::Done,
    }
}

pub(super) fn snapshot_dto(snapshot: &SnapshotRecord) -> SnapshotDto {
    SnapshotDto {
        id: snapshot.id.as_str().to_owned(),
        sequence: snapshot.sequence,
        base_commit: snapshot.base_commit.as_ref().map(commit_text),
        merge_base: snapshot.merge_base.as_ref().map(commit_text),
        head_kind: snapshot.head_kind.into(),
        head_commit: snapshot.head_commit.as_ref().map(commit_text),
        created_at: snapshot.created_at,
        truncated: snapshot.truncated,
    }
}

fn commit_text(commit: &CommitId) -> String {
    commit.as_str().to_owned()
}

pub(super) fn summary_dto(summary: &ReviewSummary) -> GitReviewSummaryDto {
    let review = &summary.review;
    GitReviewSummaryDto {
        id: review.id.as_str().to_owned(),
        root: review.root.clone(),
        title: review.title.clone(),
        comparison: (&review.comparison).into(),
        lens: ReviewLensDto::from(&review.lens),
        source_kind: ReviewSourceKindDto::from(review.comparison.source_kind()),
        state: state_dto(review.state),
        latest_sequence: summary.snapshot.sequence,
        files_changed: summary.files_changed,
        added: summary.added,
        removed: summary.removed,
        stats_complete: summary.stats_pending == 0,
        open_discussions: summary.open_discussions,
        draft_comments: summary.draft_comments,
        unsent_comments: summary.unsent_comments,
        updated_at: review.updated_at,
    }
}

fn saved_lens_dto(record: &SavedReviewLensRecord) -> SavedReviewLensDto {
    SavedReviewLensDto {
        id: record.id.as_str().to_owned(),
        name: record.name.clone(),
        kind: record.kind.into(),
        rubric: record.rubric.clone(),
        position: record.position,
        created_at: record.created_at,
        updated_at: record.updated_at,
    }
}

fn review_dto(summary: &ReviewSummary, staleness: StalenessDto) -> GitReviewDto {
    GitReviewDto::new(
        summary_dto(summary),
        snapshot_dto(&summary.snapshot),
        staleness,
    )
}
