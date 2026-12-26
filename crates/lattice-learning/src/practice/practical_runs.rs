//! Owns practical runtime execution and filesystem cleanup outside persistence.
use crate::{
    embedded_runtime::BuiltinRuntimes,
    lab_runtime::{self, LearningLabExecutionResult, LearningLabRunStatus},
    practical_dto::*,
    practical_repository::{LearningPracticalRepository, PreparedExecution, RunCleanup},
    practice::coding::problem::{ProblemCase, ProblemSpec},
    practice::kinds::program::dto::CodingRunScope,
};
use lattice_core::shared::{
    error::{AppError, Result},
    runtime::background::BackgroundTasks,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

/// The one registry of practical runs executing in this process. Built by the
/// composition root and handed to the commands that start or cancel a run, so
/// a cancel press reaches the cancellation token of the run it targets — and a
/// test never sees a run another test registered.
#[derive(Clone, Default)]
pub struct PracticalRunRegistry {
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
    generating: Arc<Mutex<HashSet<(String, String)>>>,
}

impl PracticalRunRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_generating(&self) -> std::sync::MutexGuard<'_, HashSet<(String, String)>> {
        self.generating.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Acquires a single-flight activity generation guard per `(program_id, lesson_id)`.
    pub fn acquire_generation_guard(
        &self,
        program_id: &str,
        lesson_id: &str,
    ) -> Result<PracticalGenerationGuard> {
        let key = (program_id.to_owned(), lesson_id.to_owned());
        let mut set = self.lock_generating();
        if !set.insert(key.clone()) {
            return Err(AppError::Conflict(
                "A practical activity is already being generated for this lesson. Wait for it to finish before starting another.".into(),
            ));
        }
        Ok(PracticalGenerationGuard {
            key,
            registry: self.clone(),
        })
    }

    fn register(&self, id: &str, token: CancellationToken) -> Result<ActiveRun> {
        let mut active = self.lock();
        // Do not replace the existing token when rejecting a duplicate runner.
        if active.contains_key(id) {
            return Err(AppError::ConcurrentModification {
                resource: "practical run".into(),
                details: "This run is already active.".into(),
            });
        }
        active.insert(id.into(), token);
        Ok(ActiveRun {
            id: id.into(),
            registry: self.clone(),
        })
    }

    fn token(&self, id: &str) -> Option<CancellationToken> {
        self.lock().get(id).cloned()
    }
}

struct ActiveRun {
    id: String,
    registry: PracticalRunRegistry,
}
impl Drop for ActiveRun {
    fn drop(&mut self) {
        self.registry.lock().remove(&self.id);
    }
}

pub struct PracticalGenerationGuard {
    key: (String, String),
    registry: PracticalRunRegistry,
}

impl Drop for PracticalGenerationGuard {
    fn drop(&mut self) {
        self.registry.lock_generating().remove(&self.key);
    }
}

pub async fn start_run(
    repo: &LearningPracticalRepository,
    runs: &PracticalRunRegistry,
    background: &BackgroundTasks,
    runtimes: &BuiltinRuntimes,
    request: &StartLearningPracticalRunRequestDto,
    payload_hash: &str,
) -> Result<LearningPracticalRunDto> {
    let (repo, runs, runtimes, request, hash) = (
        repo.clone(),
        runs.clone(),
        runtimes.clone(),
        request.clone(),
        payload_hash.to_owned(),
    );
    let shutdown = background.token();
    let task = background
        .spawn(async move {
            execute_run(&repo, &runs, &runtimes, &request, None, &hash, &shutdown).await
        })
        .ok_or_else(|| AppError::ServiceNotAvailable("Application is shutting down".into()))?;
    task.await
        .map_err(|error| AppError::InternalError(format!("Practical runner stopped: {error}")))?
}

/// A run of a coding problem: the learner's files against `cases`, read case by case.
#[derive(Clone)]
pub struct CodingRunStart {
    pub base: StartLearningPracticalRunRequestDto,
    pub exercise_session_id: String,
    pub scope: CodingRunScope,
    pub cases: Vec<ProblemCase>,
    /// The ids of `cases` that are the learner's own examples.
    pub mine_ids: Vec<String>,
    pub spec: ProblemSpec,
}

/// Starts a coding run as `start_run` starts a practical one, and reads its output through the language's harness.
pub async fn start_coding_run(
    repo: &LearningPracticalRepository,
    runs: &PracticalRunRegistry,
    background: &BackgroundTasks,
    runtimes: &BuiltinRuntimes,
    request: &CodingRunStart,
    payload_hash: &str,
) -> Result<LearningPracticalRunDto> {
    let (repo, runs, runtimes, request, hash) = (
        repo.clone(),
        runs.clone(),
        runtimes.clone(),
        request.clone(),
        payload_hash.to_owned(),
    );
    let shutdown = background.token();
    let task = background
        .spawn(async move {
            execute_run(
                &repo,
                &runs,
                &runtimes,
                &request.base,
                Some(&request),
                &hash,
                &shutdown,
            )
            .await
        })
        .ok_or_else(|| AppError::ServiceNotAvailable("Application is shutting down".into()))?;
    task.await
        .map_err(|error| AppError::InternalError(format!("Practical runner stopped: {error}")))?
}

pub async fn cancel_run(
    repo: &LearningPracticalRepository,
    runs: &PracticalRunRegistry,
    request: &CancelLearningPracticalRunRequestDto,
    payload_hash: &str,
) -> Result<LearningPracticalRunDto> {
    let result = repo.cancel_run(request, payload_hash).await?;
    if result.status == LearningPracticalRunStatus::Cancelled {
        let active = runs.token(&request.run_id);
        if let Some(token) = &active {
            token.cancel();
        }
        cleanup_orphan(repo.run_cleanup(&request.run_id).await?, active.is_some()).await?;
    }
    Ok(result)
}

pub async fn recover_running_runs(repo: &LearningPracticalRepository) -> Result<usize> {
    for run in repo.unfinished_runs().await? {
        // Recovery remains best effort if a container engine is unavailable.
        let _ = cleanup_orphan(run, false).await;
    }
    repo.mark_runs_interrupted().await
}

/// What the plugin's setup runs: settles the runs the last process left running. A database error is logged and
/// setup goes on; the runs are settled at the next start.
pub async fn recover_at_startup(repo: &LearningPracticalRepository) -> Result<usize> {
    recover_running_runs(repo).await.or_else(|error| {
        tracing::error!(%error, "Could not settle the practical runs the last process left running");
        Ok(0)
    })
}

async fn cleanup_orphan(run: RunCleanup, active: bool) -> Result<()> {
    if let Some(engine) = run.engine {
        lab_runtime::cleanup_interrupted_run(engine, &run.id).await?;
        if !active {
            if let Some(token) = run.owner_token {
                let run_id = run.id;
                let _ = tokio::task::spawn_blocking(move || {
                    remove_owned_workspace(&run_id, &token);
                })
                .await;
            }
        }
    }
    Ok(())
}

async fn execute_run(
    repo: &LearningPracticalRepository,
    runs: &PracticalRunRegistry,
    runtimes: &BuiltinRuntimes,
    request: &StartLearningPracticalRunRequestDto,
    coding: Option<&CodingRunStart>,
    payload_hash: &str,
    shutdown: &CancellationToken,
) -> Result<LearningPracticalRunDto> {
    let Some(prepared) = repo.prepare_run(request, coding, payload_hash).await? else {
        return repo.run(&request.run_id).await;
    };
    let unavailable_reason = match &prepared.execution {
            PreparedExecution::Container { engine, .. } => {
                let capability = lab_runtime::detect_container_engine(*engine).await;
                (!capability.available).then(|| capability.reason.unwrap_or_else(|| "The selected container runtime is unavailable.".into()))
            },
            PreparedExecution::Builtin {spec, version} if version != spec.runtime.version() =>
                Some("The activity's built-in runtime version is no longer available. Generate a new activity to use the current runtime.".into()),
            PreparedExecution::Builtin {spec, ..} => runtimes.capabilities().into_iter()
                .find(|capability| capability.id == spec.runtime && !capability.available)
                .map(|capability| capability.reason.unwrap_or_else(|| "The built-in runtime is unavailable.".into())),
        };
    if let Some(reason) = unavailable_reason {
        let result = LearningLabExecutionResult {
            status: LearningLabRunStatus::RuntimeUnavailable,
            exit_code: None,
            stdout: String::new(),
            stderr: reason,
            output_truncated: false,
            duration_ms: 0,
        };
        repo.finish_run(&prepared, result).await?;
        return repo.run(&request.run_id).await;
    }
    let token = shutdown.child_token();
    let _registration = runs.register(&request.run_id, token.clone())?;
    // A cancellation may have committed between run creation and registry
    // registration. Never launch a container for a terminal run.
    if repo.run(&request.run_id).await?.status != LearningPracticalRunStatus::Running {
        return repo.run(&request.run_id).await;
    }
    let root = run_workspace(&request.run_id);
    let mut workspace_owned = false;
    let mut ownership_marker_created = false;
    let outcome = async {
        match &prepared.execution {
            PreparedExecution::Builtin { spec, .. } => runtimes.execute(spec.clone(), token).await,
            PreparedExecution::Container { engine, spec } => {
                let owner_token = prepared.workspace_owner_token.as_deref().ok_or_else(|| {
                    AppError::InvalidState(
                        "Container run is missing its workspace ownership token.".into(),
                    )
                })?;
                let setup_root = root.clone();
                let setup_spec = spec.clone();
                let setup_run_id = request.run_id.clone();
                let setup_token = owner_token.to_owned();
                let (owned, marker_created) =
                    tokio::task::spawn_blocking(move || -> Result<(bool, bool)> {
                        if let Some(parent) = setup_root.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        if setup_root.exists() {
                            return Err(AppError::Security(
                                "A practical run workspace already exists unexpectedly.".into(),
                            ));
                        }
                        lab_runtime::materialize_workspace(&setup_root, &setup_spec)?;
                        // The workspace is ours only after materialization has
                        // atomically created the previously absent directory.
                        if let Err(err) = create_workspace_owner_marker(&setup_run_id, &setup_token)
                        {
                            cleanup_invocation_workspace(&setup_run_id, true, false);
                            return Err(err);
                        }
                        Ok((true, true))
                    })
                    .await
                    .map_err(|error| {
                        AppError::InternalError(format!("Workspace setup task failed: {error}"))
                    })??;
                workspace_owned = owned;
                ownership_marker_created = marker_created;
                lab_runtime::execute_container_lab(*engine, &root, spec, token).await
            }
        }
    }
    .await;
    if workspace_owned {
        let cleanup_run_id = request.run_id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            cleanup_invocation_workspace(
                &cleanup_run_id,
                workspace_owned,
                ownership_marker_created,
            );
        })
        .await;
    }
    let execution = match outcome {
        Ok(result) => result,
        Err(error) => LearningLabExecutionResult {
            status: if matches!(&error, AppError::ServiceNotAvailable(_)) {
                LearningLabRunStatus::RuntimeUnavailable
            } else {
                LearningLabRunStatus::Failed
            },
            exit_code: None,
            stdout: String::new(),
            stderr: error.to_string().chars().take(2_000).collect(),
            output_truncated: false,
            duration_ms: 0,
        },
    };
    repo.finish_run(&prepared, execution).await?;
    repo.run(&request.run_id).await
}

pub(crate) fn run_workspace(run_id: &str) -> PathBuf {
    std::env::temp_dir()
        .join("lattice-learning-labs")
        .join(run_id)
}

pub(crate) fn workspace_owner_marker(run_id: &str) -> PathBuf {
    run_workspace(run_id).with_extension("owner")
}

pub(crate) fn cleanup_invocation_workspace(
    run_id: &str,
    workspace_owned: bool,
    ownership_marker_created: bool,
) {
    if !workspace_owned {
        return;
    }
    // This invocation created the directory. If marker creation failed,
    // direct cleanup is still safe because materialize_workspace succeeded.
    let _ = std::fs::remove_dir_all(run_workspace(run_id));
    if ownership_marker_created {
        let _ = std::fs::remove_file(workspace_owner_marker(run_id));
    }
}

fn create_workspace_owner_marker(run_id: &str, token: &str) -> Result<()> {
    use std::io::Write;
    let path = workspace_owner_marker(run_id);
    let mut marker = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    marker.write_all(token.as_bytes())?;
    marker.sync_all()?;
    Ok(())
}

pub(crate) fn remove_owned_workspace(run_id: &str, token: &str) {
    let marker_path = workspace_owner_marker(run_id);
    if std::fs::read_to_string(&marker_path).is_ok_and(|marker| marker == token) {
        let _ = std::fs::remove_dir_all(run_workspace(run_id));
        let _ = std::fs::remove_file(marker_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_registration_preserves_the_running_cancellation_token() {
        let runs = PracticalRunRegistry::new();
        let id = uuid::Uuid::new_v4().to_string();
        let original = CancellationToken::new();
        let guard = runs.register(&id, original.clone()).unwrap();
        assert!(runs.register(&id, CancellationToken::new()).is_err());
        runs.token(&id).unwrap().cancel();
        assert!(original.is_cancelled());
        drop(guard);
        assert!(runs.token(&id).is_none());
    }

    #[test]
    fn practical_generation_guard_blocks_duplicate_lesson_runs_and_releases_on_drop() {
        let runs = PracticalRunRegistry::new();
        let first = runs
            .acquire_generation_guard("program-1", "lesson-1")
            .expect("first guard should acquire");

        let duplicate = runs.acquire_generation_guard("program-1", "lesson-1");
        assert!(matches!(duplicate, Err(AppError::Conflict(_))));

        let other_lesson = runs
            .acquire_generation_guard("program-1", "lesson-2")
            .expect("different lesson should acquire concurrently");
        let other_program = runs
            .acquire_generation_guard("program-2", "lesson-1")
            .expect("different program should acquire concurrently");

        drop(first);
        let reacquired = runs
            .acquire_generation_guard("program-1", "lesson-1")
            .expect("dropped guard should release slot");
        drop(reacquired);
        drop(other_lesson);
        drop(other_program);
        assert!(runs.lock_generating().is_empty());
    }
}
