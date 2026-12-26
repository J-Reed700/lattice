//! Every course's index: where each lives, who holds it, the background builds
//! (`learning.course_index` jobs, one at a time and never two of one course)
//! that keep it current, and its removal with its course. Builds are named by
//! the course's active versions, so repeats coalesce. Row changes serialise on
//! the index's `writing` lock and embedding on its `embedding` lock, so a
//! user's command never waits for embedding. The course open in its
//! workspace, or about to be read by a lesson, goes first ([`first`]).

use super::job::CourseIndexJob;
use super::repository;
use super::search::{CourseSearch, IndexView};
use super::sync::{self, CourseProgress};
use super::{IndexMode, COURSE_INDEX};
use crate::source_library::LearningSourceLibraryRepository;
use lattice_core::application::ports::hybrid_search::HybridSearchFactory;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;
use lattice_core::shared::runtime::jobs::{JobKindRegistration, JobRuntime, NewJob};
use lattice_core::shared::{AppError, Result};
use lattice_index::passage_index::job::build_job_config;
use lattice_index::passage_index::{
    registry, Claim, EmbedTurns, EmbedderSource, LiveIndex, LiveIndexes,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

mod activity;
mod first;
mod status;
pub use status::CourseIndexStatusDto;

pub struct CourseIndexes {
    /// `<data_dir>/course-index`.
    base_dir: PathBuf,
    database: Database,
    embedders: Arc<dyn EmbedderSource>,
    searches: Arc<dyn HybridSearchFactory>,
    pub jobs: Arc<JobRuntime>,
    /// Index directories open for readers and builds.
    live: LiveIndexes,
    /// How many readers hold each course.
    holders: parking_lot::Mutex<HashMap<String, usize>>,
    /// Where a reader's release of its index runs once the reader is gone.
    background: Arc<BackgroundTasks>,
    /// The turn order every index's embedding follows.
    turns: Arc<EmbedTurns>,
    /// The course open in its workspace, and its claim in the turn order.
    open: parking_lot::Mutex<Option<(String, Claim)>>,
}

impl CourseIndexes {
    pub fn new(
        base_dir: PathBuf,
        database: Database,
        embedders: Arc<dyn EmbedderSource>,
        searches: Arc<dyn HybridSearchFactory>,
        jobs: Arc<JobRuntime>,
        background: Arc<BackgroundTasks>,
        turns: Arc<EmbedTurns>,
    ) -> Arc<Self> {
        Arc::new(Self {
            base_dir,
            database,
            embedders,
            searches,
            jobs,
            live: LiveIndexes::default(),
            holders: parking_lot::Mutex::new(HashMap::new()),
            background,
            turns,
            open: parking_lot::Mutex::new(None),
        })
    }

    /// The build job kind; registering it resumes the builds the last process
    /// left running.
    pub fn job_kind(self: &Arc<Self>) -> JobKindRegistration {
        JobKindRegistration {
            kind: COURSE_INDEX.into(),
            handler: Arc::new(CourseIndexJob::new(Arc::downgrade(self))),
            config: build_job_config(),
        }
    }

    fn repository(&self) -> LearningSourceLibraryRepository {
        LearningSourceLibraryRepository::new(self.database.clone())
    }

    /// The directory of `program`'s index. A program id is an opaque UUID,
    /// so it names the directory as it is; anything else is refused, so no
    /// id can point outside the base.
    pub fn dir_of(&self, program: &str) -> Result<PathBuf> {
        uuid::Uuid::parse_str(program)
            .map_err(|_| AppError::InvalidInput("Invalid program ID".into()))?;
        Ok(self.base_dir.join(program))
    }

    /// `program`'s index for a reader, open until the reader drops it. Its
    /// view searches by text until the reader's first `ensure_current`.
    pub async fn search(
        self: &Arc<Self>,
        program: &str,
        cancel: CancellationToken,
    ) -> Result<CourseSearch> {
        let index = self.live.acquire(&self.dir_of(program)?).await?;
        let view = IndexView::of(&index.store, IndexMode::Lexical, None, &*self.searches);
        Ok(CourseSearch::new(
            Arc::clone(self),
            program.to_string(),
            index,
            cancel,
            view,
        ))
    }

    /// Brings `program`'s index in line with the course and embeds what is
    /// pending: the one step every build and reader runs.
    pub async fn ensure_current(
        &self,
        program: &str,
        cancel: &CancellationToken,
        progress: &mut dyn CourseProgress,
    ) -> Result<IndexMode> {
        let index = self.live.acquire(&self.dir_of(program)?).await?;
        let lease = self.live.lease(Arc::clone(&index));
        let outcome = self.bring_current(&index, program, cancel, progress).await;
        lease.release().await;
        outcome.map(|view| view.mode)
    }

    /// One full run over an open index: rows brought in line, then every
    /// pending passage embedded. A run that finds another embedding (a
    /// background build) waits for it, which is doing the same work.
    pub(super) async fn bring_current(
        &self,
        index: &LiveIndex,
        program: &str,
        cancel: &CancellationToken,
        progress: &mut dyn CourseProgress,
    ) -> Result<IndexView> {
        let repo = self.repository();
        let Some(embedder) = self.embedders.embedder().await else {
            let _writing = locked(&index.writing, cancel).await?;
            let versions = sync::sync_rows(&repo, program, index, None, progress).await?;
            let mode = sync::settle(&index.store, None, program, &versions).await?;
            return Ok(IndexView::of(&index.store, mode, None, &*self.searches));
        };
        let _embedding = match index.embedding.try_lock() {
            Ok(embedding) => embedding,
            Err(_) => {
                progress.waiting();
                locked(&index.embedding, cancel).await?
            }
        };
        let (engine, versions) = {
            let _writing = locked(&index.writing, cancel).await?;
            // Prepared first: a new model drops the old vectors, so removals
            // apply to the vectors searches read.
            let engine = index.prepare(embedder).await?;
            let versions = sync::sync_rows(&repo, program, index, Some(&engine), progress).await?;
            (engine, versions)
        };
        sync::embed(
            &index.store,
            &engine,
            &self.turns,
            &versions,
            program,
            cancel,
            progress,
        )
        .await?;
        let mode = sync::settle(&index.store, Some(&engine), program, &versions).await?;
        Ok(IndexView::of(
            &index.store,
            mode,
            Some(engine),
            &*self.searches,
        ))
    }

    /// The text-only step, for a user's command: rows brought in line (new
    /// versions chunked, retired ones dropped), nothing embedded. What is
    /// already embedded is searched by meaning; a build is queued for the
    /// rest, and until it runs the mode says `Partial`. Never waits for
    /// embedding.
    pub(super) async fn bring_text_current(
        &self,
        index: &LiveIndex,
        program: &str,
    ) -> Result<IndexView> {
        let embedder = self.embedders.embedder().await;
        let (engine, versions) = {
            let _writing = index.writing.lock().await;
            // The vectors are loaded (or, for a new model, dropped) only while
            // no run is embedding; otherwise this reads the ones that run fills.
            let engine = match (embedder, index.embedding.try_lock()) {
                (Some(embedder), Ok(_embedding)) => Some(index.prepare(embedder).await?),
                (Some(_), Err(_)) => index.engine(),
                (None, _) => None,
            };
            let versions = sync::sync_rows(
                &self.repository(),
                program,
                index,
                engine.as_ref(),
                &mut sync::Silent,
            )
            .await?;
            (engine, versions)
        };
        let mode = sync::settle(&index.store, engine.as_ref(), program, &versions).await?;
        if matches!(mode, IndexMode::Partial { .. }) {
            if let Err(error) = self.queue_build(program, Rerun::Yes).await {
                warn!(%error, program, "Could not queue a course index build");
            }
        }
        Ok(IndexView::of(&index.store, mode, engine, &*self.searches))
    }

    /// A reader took `program`.
    pub(super) fn hold(&self, program: &str) {
        *self.holders.lock().entry(program.to_string()).or_default() += 1;
    }

    /// A reader let `program` go: its count drops now, its `LiveIndexes`
    /// lease drops synchronously, and the last user's store close runs on the
    /// background runtime when one is available.
    pub(super) fn let_go(self: &Arc<Self>, program: &str, index: &Arc<LiveIndex>) {
        {
            let mut holders = self.holders.lock();
            if let Some(count) = holders.get_mut(program) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    holders.remove(program);
                }
            }
        }
        // Always decrement the LiveIndexes lease synchronously so dropping a
        // reader outside a Tokio runtime or during shutdown never leaks a lease.
        let Some((closing, reg)) = self.live.release_for_close(index) else {
            return;
        };
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            drop(closing);
            drop(reg);
            return;
        };
        let close_state = Arc::new(parking_lot::Mutex::new(Some((closing, reg))));
        let task_state = Arc::clone(&close_state);
        if self
            .background
            .spawn(async move {
                let taken = task_state.lock().take();
                if let Some((closing, reg)) = taken {
                    let _reg = reg;
                    closing.store.close().await;
                    drop(closing);
                }
            })
            .is_some()
        {
            return;
        }
        let taken = close_state.lock().take();
        if let Some((closing, reg)) = taken {
            handle.spawn(async move {
                let _reg = reg;
                closing.store.close().await;
                drop(closing);
            });
        }
    }

    fn held(&self, program: &str) -> bool {
        self.holders.lock().contains_key(program)
    }

    /// `program`'s sources changed: queue a build of its index, unless a
    /// reader holds it and will bring it current itself. Never fails its
    /// caller: the next reader brings the index current anyway.
    pub async fn refresh(&self, program: &str) {
        if self.held(program) {
            return;
        }
        if let Err(error) = self.queue_build(program, Rerun::No).await {
            warn!(%error, program, "Could not queue a course index build");
        }
    }

    /// Queues a build of `program` at its current revision, for the active
    /// model. Without one there is nothing to embed, and nothing is queued.
    async fn queue_build(&self, program: &str, rerun: Rerun) -> Result<()> {
        self.dir_of(program)?;
        let Some(identity) = self.embedders.identity().await else {
            return Ok(());
        };
        let versions = self.repository().active_versions(program).await?;
        let stamp = sync::stamp(&sync::revision(&versions), &identity);
        self.queue_stamp(program, &stamp, rerun).await
    }

    /// Queues a build of `program` named by `stamp`, so asking again for the
    /// same revision and model is the same job. Finished builds under other
    /// names are forgotten, keeping one per course in the history; a finished
    /// build under this name is forgotten too when the caller knows the index
    /// is still not current, so the build runs again.
    pub(super) async fn queue_stamp(&self, program: &str, stamp: &str, rerun: Rerun) -> Result<()> {
        // A build that stopped the app waits, visible, for the learner's retry.
        if self
            .jobs
            .store()
            .last_run_stopped_the_app(COURSE_INDEX, program)
            .await?
        {
            return Ok(());
        }
        let operation_id = build_name(program, stamp);
        for old in self
            .jobs
            .store()
            .list_for_subject(COURSE_INDEX, program)
            .await?
        {
            let forget = old.operation_id != operation_id || rerun == Rerun::Yes;
            if old.status.is_finished() && forget {
                if let Err(error) = self.jobs.store().delete(&old.id).await {
                    warn!(%error, job_id = %old.id, "Could not forget a course index build");
                }
            }
        }
        self.jobs
            .submit(&NewJob {
                kind: COURSE_INDEX.into(),
                subject_id: Some(program.to_string()),
                operation_id,
                payload_hash: stamp.to_string(),
                requested: serde_json::json!({ "programId": program }),
                progress_total: 100,
                message: "Queued".into(),
            })
            .await?;
        self.first_if_awaited(program).await;
        Ok(())
    }

    /// Queues a build for every course whose index is not current: a course
    /// with sources whose index has not recorded its revision as embedded.
    /// A current course queues nothing. Without an embedding model nothing
    /// is queued: a build would add nothing a reader's own step does not.
    /// Returns how many builds were queued; they run one at a time.
    pub async fn backfill(&self) -> Result<usize> {
        let Some(identity) = self.embedders.identity().await else {
            return Ok(0);
        };
        let recorded: HashMap<String, String> = registry::list(&self.base_dir)
            .await
            .into_iter()
            .filter_map(|entry| {
                let program = entry.dir.file_name()?.to_str()?.to_string();
                Some((program, entry.meta.get(sync::META_REVISION)?.clone()))
            })
            .collect();
        let programs = repository::program_ids(&self.database).await?;
        let repo = self.repository();
        let mut queued = 0;
        for program in programs {
            let versions = repo.active_versions(&program).await?;
            if versions.is_empty() {
                continue;
            }
            let stamp = sync::stamp(&sync::revision(&versions), &identity);
            if recorded.get(&program) == Some(&stamp) {
                continue;
            }
            match self.queue_stamp(&program, &stamp, Rerun::Yes).await {
                Ok(()) => queued += 1,
                Err(error) => warn!(%error, program, "Could not queue a course index build"),
            }
        }
        info!(
            queued,
            "Queued course index builds for courses not yet current"
        );
        Ok(queued)
    }

    /// The course is gone: its builds stop and are forgotten, and its
    /// directory is removed.
    pub async fn delete(&self, program: &str) {
        let Ok(dir) = self.dir_of(program) else {
            return;
        };
        match self
            .jobs
            .store()
            .list_for_subject(COURSE_INDEX, program)
            .await
        {
            Ok(builds) => {
                for job in builds {
                    if !job.status.is_finished() {
                        if let Err(error) = self.jobs.cancel(&job.id).await {
                            warn!(%error, job_id = %job.id, "Could not cancel a course index build");
                        }
                        self.jobs.finished(&job.id).await;
                    }
                    if let Err(error) = self.jobs.store().delete(&job.id).await {
                        warn!(%error, job_id = %job.id, "Could not forget a course index build");
                    }
                }
            }
            Err(error) => warn!(%error, program, "Could not list a course's index builds"),
        }
        self.live.evict_and_close(&dir).await;
        remove_dir(&dir).await;
    }

    /// Removes `program`'s index directory and nothing else: for a build that
    /// finds its course gone, which must not wait for itself to stop.
    pub(super) async fn remove_index(&self, program: &str) {
        if let Ok(dir) = self.dir_of(program) {
            self.live.evict_and_close(&dir).await;
            remove_dir(&dir).await;
        }
    }

    /// Removes the index of every course that no longer exists: a course
    /// deleted while the app was not running, or whose directory a delete
    /// could not remove. Only directories named by a program id are touched.
    pub async fn sweep(&self) -> Result<()> {
        let Ok(mut entries) = tokio::fs::read_dir(&self.base_dir).await else {
            return Ok(());
        };
        let mut candidates = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if uuid::Uuid::parse_str(&name).is_ok()
                && entry.file_type().await.is_ok_and(|kind| kind.is_dir())
            {
                candidates.push((name, entry.path()));
            }
        }
        drop(entries);
        if candidates.is_empty() {
            return Ok(());
        }
        let programs: HashSet<String> = repository::program_ids(&self.database)
            .await?
            .into_iter()
            .collect();
        for (name, path) in candidates {
            if !programs.contains(&name) {
                self.live.evict_and_close(&path).await;
                remove_dir(&path).await;
            }
        }
        Ok(())
    }

    /// Drops any open workspace claim and closes all live course index pools.
    pub async fn close_all(&self) {
        *self.open.lock() = None;
        self.live.close_all().await;
    }

    /// Whether `program` still exists.
    pub(super) async fn exists(&self, program: &str) -> Result<bool> {
        repository::program_exists(&self.database, program).await
    }

    /// Brings `program`'s index current with no one watching: for a test, or
    /// a caller that only needs the mode.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn ensure_current_quietly(&self, program: &str) -> Result<IndexMode> {
        self.ensure_current(program, &CancellationToken::new(), &mut sync::Silent)
            .await
    }
}

/// The operation id a build of `program` at `stamp` is queued under.
pub(super) fn build_name(program: &str, stamp: &str) -> String {
    format!("course-index:{program}:{stamp}")
}

/// Whether a build may run again for a revision it already finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rerun {
    /// No: the same revision is the same build (a capture asked again).
    No,
    /// Yes: the index is known not to be current at this revision.
    Yes,
}

/// `lock`, unless `cancel` fires first.
async fn locked<'a>(
    lock: &'a tokio::sync::Mutex<()>,
    cancel: &CancellationToken,
) -> Result<tokio::sync::MutexGuard<'a, ()>> {
    tokio::select! {
        guard = lock.lock() => Ok(guard),
        () = cancel.cancelled() => Err(AppError::InvalidState(
            "Stopped while waiting for the course's reference index".into(),
        )),
    }
}

/// Removes an index directory; one already gone is fine.
async fn remove_dir(dir: &Path) {
    lattice_index::passage_index::store::evict_read_only_pool(dir).await;
    match lattice_core::shared::fs::removal::remove_written_dir(dir.to_path_buf()).await {
        Ok(()) => info!(dir = %dir.display(), "Removed a course index"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => warn!(dir = %dir.display(), %error, "Could not remove a course index"),
    }
}
