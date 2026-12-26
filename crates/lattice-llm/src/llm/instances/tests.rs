use super::*;
use crate::llm::engine::sidecar_manager::weights_fixture::sparse_file;
use crate::llm::engine::sidecar_manager::SidecarHandle;
use lattice_core::application::contracts::settings::LocalModelConfigDto;
use lattice_core::application::ports::llm_port::{
    CompletionRequest, CompletionResponse, ModelOrigin, Pace,
};
use lattice_core::application::services::model_contract::legacy;
use lattice_core::domain::models::fit::{Footprint, ServerBuffers};
use lattice_core::domain::models::model_ref::CloudProvider;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const GIB: u64 = 1024 * 1024 * 1024;

/// The pace every fake loaded model reports.
const FAKE_PACE: Pace = Pace {
    prompt_tokens_per_second: 850.0,
    output_tokens_per_second: 11.3,
};

/// A loaded model that says when it is unloaded.
struct FakeLlm {
    name: String,
    unloaded: Arc<AtomicBool>,
    /// The server it is a client of, in the tests that stop one.
    _server: Option<Arc<SidecarHandle>>,
}

impl Drop for FakeLlm {
    fn drop(&mut self) {
        self.unloaded.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for FakeLlm {
    async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text(self.name.clone()))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for FakeLlm {
    fn model_name(&self) -> &str {
        &self.name
    }

    fn max_context_tokens(&self) -> usize {
        8_704
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for FakeLlm {}

impl lattice_core::application::ports::BackendTelemetry for FakeLlm {
    fn pace(&self) -> Option<Pace> {
        Some(FAKE_PACE)
    }
}

impl lattice_core::application::ports::PromptCacheControl for FakeLlm {}

/// A budget that answers from `answer`, given whether the watched model has
/// been unloaded, and counts how often it was asked.
struct FakeBudget {
    answer: Box<dyn Fn(bool) -> Admission + Send + Sync>,
    watched: Arc<AtomicBool>,
    asked: AtomicUsize,
}

impl FakeBudget {
    fn always(admission: Admission) -> Self {
        Self::until_unloaded(Arc::new(AtomicBool::new(false)), move |_| admission)
    }

    fn until_unloaded(
        watched: Arc<AtomicBool>,
        answer: impl Fn(bool) -> Admission + Send + Sync + 'static,
    ) -> Self {
        Self {
            answer: Box::new(answer),
            watched,
            asked: AtomicUsize::new(0),
        }
    }
}

#[async_trait::async_trait]
impl GpuBudget for FakeBudget {
    async fn admission(&self, _: &std::path::Path, _: LocalServerOptions) -> Admission {
        self.asked.fetch_add(1, Ordering::SeqCst);
        (self.answer)(self.watched.load(Ordering::SeqCst))
    }
    async fn server_admission(&self, _: &SidecarConfig) -> Admission {
        self.asked.fetch_add(1, Ordering::SeqCst);
        (self.answer)(self.watched.load(Ordering::SeqCst))
    }
    async fn context_fit(&self, _: &std::path::Path) -> crate::llm::instances::ContextFit {
        crate::llm::instances::ContextFit::default()
    }
    fn trained_window(&self, _: &std::path::Path) -> Option<u32> {
        None
    }
}

/// A downloaded model whose file holds `bytes` bytes of weights.
fn local_model(dir: &tempfile::TempDir, name: &str, bytes: u64) -> LocalModel {
    let path = dir.path().join(format!("{name}.gguf"));
    sparse_file(&path, bytes);
    LocalModel {
        name: name.to_owned(),
        path,
    }
}

fn local_key(model_id: &str) -> ModelKey {
    ModelKey {
        model: ModelRef::Local {
            model_id: model_id.to_owned(),
        },
        launch: Some(LocalServerOptions::default()),
        tuning: Tuning::Standard,
    }
}

fn on_gpu(name: &str, unloaded: &Arc<AtomicBool>) -> CreatedLlm {
    CreatedLlm {
        llm: Arc::new(FakeLlm {
            name: name.to_owned(),
            unloaded: Arc::clone(unloaded),
            _server: None,
        }),
        server: Some(ServerFacts {
            context_size: 8_704,
            n_gpu_layers: 99,
            buffers: ServerBuffers::chat(false),
            degraded: None,
            exit: None,
        }),
    }
}

fn chat_holder(title: &str) -> Holder {
    Holder {
        role: ModelRole::Chat,
        work: title.to_owned(),
    }
}

async fn acquire_local(
    instances: &LlmInstances,
    budget: &FakeBudget,
    local: &LocalModel,
    holder: Option<Holder>,
    unloaded: &Arc<AtomicBool>,
) -> Result<Acquired> {
    instances
        .acquire(
            Acquire {
                key: local_key(&local.name),
                epoch: instances.epoch(),
                holder,
                local: Some(local),
                role: ModelRole::Chat,
            },
            budget,
            || async { Ok(on_gpu(&local.name, unloaded)) },
        )
        .await
}

fn short() -> Admission {
    Admission::Short {
        needed: Footprint {
            weights: 5 * GIB,
            cache: GIB,
            state: 0,
            checkpoints: 0,
            compute: 0,
            window: 8_704,
        },
        spare: 3 * GIB,
    }
}

fn tight() -> Admission {
    Admission::Tight {
        needed: Footprint {
            weights: 5 * GIB,
            cache: GIB,
            state: 0,
            checkpoints: 0,
            compute: 0,
            window: 8_704,
        },
        spare: 3 * GIB,
    }
}

fn fits() -> Admission {
    Admission::Fits {
        needed: Footprint {
            weights: 5 * GIB,
            cache: GIB,
            state: 0,
            checkpoints: 0,
            compute: 0,
            window: 8_704,
        },
        spare: 7 * GIB,
    }
}

#[tokio::test]
async fn a_server_that_fits_is_loaded_after_one_check() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1_000);
    let instances = LlmInstances::new();
    let budget = FakeBudget::always(fits());
    let unloaded = Arc::new(AtomicBool::new(false));

    let acquired = acquire_local(&instances, &budget, &local, None, &unloaded)
        .await
        .unwrap();

    assert_eq!(acquired.loaded.name, "ornith");
    assert_eq!(
        acquired.loaded.gpu_bytes,
        Some(1_000),
        "an unreadable header counts its weights"
    );
    assert_eq!(budget.asked.load(Ordering::SeqCst), 1);
}

/// A server outside the pool, as the embedding server is to admission.
struct FakeIdleServer {
    /// What stopping it frees while it is idle; `None` while it is busy.
    bytes: Option<u64>,
    stopped: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl IdleServer for FakeIdleServer {
    fn name(&self) -> String {
        "embedding".to_owned()
    }
    fn idle_gpu_bytes(&self) -> Option<u64> {
        self.bytes.filter(|_| !self.stopped.load(Ordering::SeqCst))
    }
    async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

fn with_idle_server(bytes: Option<u64>, stopped: &Arc<AtomicBool>) -> LlmInstances {
    LlmInstances::new().with_evictable(Arc::new(FakeIdleServer {
        bytes,
        stopped: Arc::clone(stopped),
    }))
}

#[tokio::test]
async fn an_idle_embedding_server_is_stopped_when_no_idle_model_frees_enough() {
    let dir = tempfile::tempdir().unwrap();
    let wanted = local_model(&dir, "wanted", 1);
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);
    let budget =
        FakeBudget::until_unloaded(
            Arc::clone(&stopped),
            |stopped| {
                if stopped {
                    fits()
                } else {
                    short()
                }
            },
        );

    acquire_local(
        &instances,
        &budget,
        &wanted,
        None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();

    assert!(
        stopped.load(Ordering::SeqCst),
        "the idle server was stopped"
    );
    assert_eq!(
        budget.asked.load(Ordering::SeqCst),
        2,
        "checked again after"
    );
}

#[tokio::test]
async fn a_busy_embedding_server_is_left_running_and_the_model_starts_anyway() {
    let dir = tempfile::tempdir().unwrap();
    let wanted = local_model(&dir, "wanted", 1);
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(None, &stopped);
    let budget = FakeBudget::always(short());

    acquire_local(
        &instances,
        &budget,
        &wanted,
        None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();

    assert!(!stopped.load(Ordering::SeqCst));
    assert_eq!(budget.asked.load(Ordering::SeqCst), 1);
}

fn pooling_config() -> SidecarConfig {
    SidecarConfig::for_model(std::path::PathBuf::from("/models/embedder.gguf"))
}

fn fits_after(stopped: &Arc<AtomicBool>) -> FakeBudget {
    FakeBudget::until_unloaded(
        Arc::clone(stopped),
        |stopped| {
            if stopped {
                fits()
            } else {
                short()
            }
        },
    )
}

#[tokio::test]
async fn a_claim_on_idle_models_makes_room_and_keeps_the_turn() {
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);

    let (seated, turn) = instances
        .claim_gpu(
            "embedder",
            &pooling_config(),
            GpuClaim::IdleModels,
            &fits_after(&stopped),
        )
        .await;

    assert!(seated);
    assert!(turn.is_some(), "a server taking GPU memory keeps the turn");
    assert!(stopped.load(Ordering::SeqCst));
}

/// Indexing never overfills a card a chat is using: it runs elsewhere until
/// the model is idle.
#[tokio::test]
async fn a_claim_that_frees_too_little_seats_nothing() {
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(None, &stopped);

    let (seated, turn) = instances
        .claim_gpu(
            "embedder",
            &pooling_config(),
            GpuClaim::IdleModels,
            &FakeBudget::always(short()),
        )
        .await;

    assert!(!seated);
    assert!(turn.is_none(), "a server off the GPU holds no turn");
}

/// A search's embedder takes what is free and never stops anything for it.
#[tokio::test]
async fn a_claim_on_spare_memory_stops_nothing() {
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);
    let config = pooling_config();
    let claim = |outcome| {
        let instances = &instances;
        let config = &config;
        async move {
            let (seated, turn) = instances
                .claim_gpu(
                    "embedder",
                    config,
                    GpuClaim::Spare,
                    &FakeBudget::always(outcome),
                )
                .await;
            (seated, turn.is_some())
        }
    };

    assert_eq!(claim(short()).await, (false, false));
    assert_eq!(claim(fits()).await, (true, true));
    assert_eq!(
        claim(tight()).await,
        (true, true),
        "the margin is room for a claim"
    );
    assert_eq!(
        claim(Admission::Shared).await,
        (true, false),
        "a server already running starts nothing"
    );
    assert_eq!(claim(Admission::Unmetered).await, (false, false));
    assert_eq!(claim(Admission::NoOffload).await, (false, false));
    assert!(!stopped.load(Ordering::SeqCst));
}

/// The reranker has nowhere else to run, so an idle embedder gives way for it.
/// A chat model never does.
#[tokio::test]
async fn a_claim_on_idle_servers_stops_them_and_leaves_an_idle_model_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let idle = local_model(&dir, "idle", 7 * GIB);
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);
    let model_unloaded = Arc::new(AtomicBool::new(false));
    acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &idle,
        None,
        &model_unloaded,
    )
    .await
    .unwrap();

    let (seated, turn) = instances
        .claim_gpu(
            "reranker",
            &pooling_config(),
            GpuClaim::IdleServers,
            &fits_after(&stopped),
        )
        .await;

    assert!(seated);
    assert!(turn.is_some());
    assert!(stopped.load(Ordering::SeqCst));
    assert!(!model_unloaded.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_claim_that_fits_in_the_margin_leaves_the_others_where_they_are() {
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);

    for claim in [GpuClaim::IdleServers, GpuClaim::IdleModels] {
        let (seated, _) = instances
            .claim_gpu(
                "reranker",
                &pooling_config(),
                claim,
                &FakeBudget::always(tight()),
            )
            .await;
        assert!(seated);
    }
    assert!(!stopped.load(Ordering::SeqCst));
}

/// A chat model in the margin still asks for it back: it can use the room.
#[tokio::test]
async fn a_chat_model_that_only_fits_in_the_margin_stops_an_idle_server() {
    let dir = tempfile::tempdir().unwrap();
    let wanted = local_model(&dir, "wanted", 1);
    let stopped = Arc::new(AtomicBool::new(false));
    let instances = with_idle_server(Some(3 * GIB), &stopped);

    acquire_local(
        &instances,
        &FakeBudget::always(tight()),
        &wanted,
        None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();

    assert!(stopped.load(Ordering::SeqCst));
}

/// A GPU that does not report its memory may be full: a search stays off it,
/// and only indexing, too slow elsewhere, takes the chance.
#[tokio::test]
async fn only_indexing_takes_a_gpu_that_does_not_report_its_memory() {
    let instances = LlmInstances::new();
    let budget = FakeBudget::always(Admission::Unmetered);
    let config = pooling_config();

    for (claim, seated) in [
        (GpuClaim::Spare, false),
        (GpuClaim::IdleServers, false),
        (GpuClaim::IdleModels, true),
    ] {
        let (outcome, turn) = instances
            .claim_gpu("embedder", &config, claim, &budget)
            .await;
        assert_eq!(outcome, seated, "{claim:?}");
        assert!(turn.is_none(), "nothing is priced, so nothing is held");
    }
}

#[tokio::test]
async fn an_idle_model_is_evicted_to_make_room_and_the_new_one_loads() {
    let dir = tempfile::tempdir().unwrap();
    let (idle, wanted) = (
        local_model(&dir, "idle", 7 * GIB),
        local_model(&dir, "wanted", 1),
    );
    let instances = LlmInstances::new();
    let idle_unloaded = Arc::new(AtomicBool::new(false));
    acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &idle,
        None,
        &idle_unloaded,
    )
    .await
    .unwrap();

    let budget = FakeBudget::until_unloaded(Arc::clone(&idle_unloaded), |unloaded| {
        if unloaded {
            fits()
        } else {
            short()
        }
    });
    let wanted_unloaded = Arc::new(AtomicBool::new(false));
    let acquired = acquire_local(&instances, &budget, &wanted, None, &wanted_unloaded)
        .await
        .expect("evicting the idle model makes room");

    assert_eq!(acquired.loaded.name, "wanted");
    assert!(
        idle_unloaded.load(Ordering::SeqCst),
        "the idle model was unloaded"
    );
    assert_eq!(
        budget.asked.load(Ordering::SeqCst),
        2,
        "checked again after evicting"
    );
    let loaded: Vec<_> = instances.snapshot().into_iter().map(|m| m.model).collect();
    assert_eq!(loaded, vec![local_key("wanted").model]);
}

/// The GPU memory comes back when the process is gone, not when it is told to
/// go.
#[tokio::test]
async fn the_next_server_is_priced_only_once_the_evicted_one_has_exited() {
    let dir = tempfile::tempdir().unwrap();
    let (idle, wanted) = (
        local_model(&dir, "idle", 7 * GIB),
        local_model(&dir, "wanted", 1),
    );
    let instances = LlmInstances::new();
    let (server, kill, exited) = SidecarHandle::with_test_signals();
    instances
        .acquire(
            Acquire {
                key: local_key("idle"),
                epoch: instances.epoch(),
                holder: None,
                local: Some(&idle),
                role: ModelRole::Chat,
            },
            &FakeBudget::always(fits()),
            || async {
                Ok(CreatedLlm {
                    server: Some(ServerFacts {
                        context_size: 8_704,
                        n_gpu_layers: 99,
                        buffers: ServerBuffers::chat(false),
                        degraded: None,
                        exit: server.exit(),
                    }),
                    llm: Arc::new(FakeLlm {
                        name: "idle".into(),
                        unloaded: Arc::default(),
                        _server: Some(server),
                    }),
                })
            },
        )
        .await
        .unwrap();

    let budget = FakeBudget::always(short());
    let unloaded = Arc::default();
    let load = acquire_local(&instances, &budget, &wanted, None, &unloaded);
    tokio::pin!(load);
    tokio::select! {
        biased;
        _ = &mut load => panic!("it started beside a server that had not exited"),
        () = kill.notified() => {}
    }
    assert!(futures::poll!(&mut load).is_pending());
    assert_eq!(budget.asked.load(Ordering::SeqCst), 1);

    exited.send(true).expect("the load is waiting for the exit");
    load.await.expect("the wanted model loads");
    assert_eq!(
        budget.asked.load(Ordering::SeqCst),
        2,
        "priced again once the memory was free"
    );
}

#[tokio::test]
async fn no_room_beside_running_work_still_starts_and_unloads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (busy, wanted) = (
        local_model(&dir, "Qwen3.5-27B", 16 * GIB),
        local_model(&dir, "Ornith-1.5-9B", 1),
    );
    let instances = LlmInstances::new();
    let busy_unloaded = Arc::new(AtomicBool::new(false));
    let held = acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &busy,
        Some(chat_holder("Research notes")),
        &busy_unloaded,
    )
    .await
    .unwrap()
    .into_port();
    let loads = AtomicUsize::new(0);

    let started = instances
        .acquire(
            Acquire {
                key: local_key("Ornith-1.5-9B"),
                epoch: instances.epoch(),
                holder: Some(chat_holder("Other chat")),
                local: Some(&wanted),
                role: ModelRole::Chat,
            },
            &FakeBudget::always(short()),
            || async {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(on_gpu("Ornith-1.5-9B", &Arc::new(AtomicBool::new(false))))
            },
        )
        .await
        .expect("the estimate never refuses a load");

    assert_eq!(started.loaded.name, "Ornith-1.5-9B");
    assert_eq!(loads.load(Ordering::SeqCst), 1, "it was started anyway");
    assert!(
        !busy_unloaded.load(Ordering::SeqCst),
        "the busy model was not unloaded"
    );
    assert_eq!(held.model_name(), "Qwen3.5-27B");
}

#[tokio::test]
async fn admission_is_skipped_when_the_gpu_reports_no_memory_and_for_remote_models() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1);
    let instances = LlmInstances::new();
    let unmetered = FakeBudget::always(Admission::Unmetered);
    assert!(acquire_local(
        &instances,
        &unmetered,
        &local,
        None,
        &Arc::new(AtomicBool::new(false))
    )
    .await
    .is_ok());

    let never = FakeBudget::always(short());
    let remote = instances
        .acquire(
            Acquire {
                key: ModelKey {
                    model: ModelRef::Ollama {
                        model: "qwen3:8b".into(),
                    },
                    launch: None,
                    tuning: Tuning::Standard,
                },
                epoch: instances.epoch(),
                holder: None,
                local: None,
                role: ModelRole::Chat,
            },
            &never,
            || async {
                Ok(CreatedLlm {
                    llm: Arc::new(FakeLlm {
                        name: "qwen3:8b".into(),
                        unloaded: Arc::new(AtomicBool::new(false)),
                        _server: None,
                    }),
                    server: None,
                })
            },
        )
        .await
        .unwrap();
    assert_eq!(never.asked.load(Ordering::SeqCst), 0);
    assert_eq!(remote.loaded.gpu_bytes, None);
}

#[tokio::test]
async fn a_pinned_model_counts_its_holder_until_the_last_clone_drops() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1);
    let instances = LlmInstances::new();
    let pinned = acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &local,
        Some(chat_holder("Notes")),
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap()
    .into_port();
    let handed_to_a_subtask = Arc::clone(&pinned);
    let in_use = |instances: &LlmInstances| {
        let loaded = instances.snapshot().remove(0);
        (loaded.in_flight, loaded.pinned_by)
    };

    assert_eq!(in_use(&instances), (1, vec!["chat: Notes".to_owned()]));
    assert_eq!(
        pinned
            .complete(&legacy::completion(legacy::Completion::default()))
            .await
            .unwrap()
            .text,
        "ornith"
    );
    drop(pinned);
    assert_eq!(in_use(&instances).0, 1, "a clone still holds it");
    drop(handed_to_a_subtask);
    assert_eq!(in_use(&instances), (0, vec![]));
}

/// A pinned model answers for the loaded one in everything, its measured
/// pace included, so a job holding it can size its work by that pace.
#[tokio::test]
async fn a_pinned_model_reports_the_loaded_models_pace() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1);
    let instances = LlmInstances::new();
    let pinned = acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &local,
        None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap()
    .into_port();
    assert_eq!(pinned.pace(), Some(FAKE_PACE));
}

#[tokio::test]
async fn a_degraded_start_is_carried_with_the_model() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 4_096);
    let instances = LlmInstances::new();
    let reason = "requested llama-server (GPU, 8704 ctx) but running llama-server (CPU, 4096 ctx)";

    let acquired = instances
        .acquire(
            Acquire {
                key: local_key("ornith"),
                epoch: instances.epoch(),
                holder: None,
                local: Some(&local),
                role: ModelRole::Chat,
            },
            &FakeBudget::always(fits()),
            || async {
                Ok(CreatedLlm {
                    server: Some(ServerFacts {
                        context_size: 4_096,
                        n_gpu_layers: 0,
                        buffers: ServerBuffers::chat(false),
                        degraded: Some(reason.to_owned()),
                        exit: None,
                    }),
                    ..on_gpu("ornith", &Arc::new(AtomicBool::new(false)))
                })
            },
        )
        .await
        .unwrap();

    assert_eq!(acquired.loaded.degraded(), Some(reason));
    assert_eq!(
        acquired.loaded.gpu_bytes,
        Some(0),
        "a CPU server holds no GPU memory"
    );
    assert_eq!(instances.snapshot()[0].degraded.as_deref(), Some(reason));
}

#[tokio::test]
async fn the_loaded_chat_model_is_the_last_default_handed_out_and_never_a_load() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1);
    let instances = LlmInstances::new();
    assert!(instances.current_model().is_none());

    let acquired = acquire_local(
        &instances,
        &FakeBudget::always(fits()),
        &local,
        None,
        &Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();
    assert!(
        instances.current_model().is_none(),
        "not remembered as the default"
    );
    instances.remember_default(&local_key("ornith"));
    let current = instances.current_model().expect("the default is loaded");
    assert!(Arc::ptr_eq(&current, &acquired.loaded.llm));

    instances.invalidate(&InvalidationCause::ModelDeleted {
        model_id: "ornith".into(),
    });
    assert!(instances.current_model().is_none());
    assert_eq!(
        current.model_name(),
        "ornith",
        "holders keep what they hold"
    );
}

fn settings() -> LLMSettingsDto {
    LLMSettingsDto {
        local_model_configs: [("a".to_owned(), LocalModelConfigDto::default())].into(),
        ..LLMSettingsDto::default()
    }
}

/// One key of every kind, launched as `settings` launch them.
fn keys(settings: &LLMSettingsDto) -> Vec<ModelKey> {
    let model = |model: ModelRef| ModelKey {
        launch: crate::llm::loading::launch_profile_for(&model, settings),
        model,
        tuning: Tuning::Standard,
    };
    vec![
        model(ModelRef::Local {
            model_id: "a".into(),
        }),
        model(ModelRef::Local {
            model_id: "b".into(),
        }),
        model(ModelRef::Ollama {
            model: "qwen3:8b".into(),
        }),
        model(ModelRef::LlamaCpp {
            model: "qwen3.5-27b".into(),
        }),
        model(ModelRef::Cloud {
            provider: CloudProvider::Openai,
            model: "gpt-x".into(),
        }),
        ModelKey {
            tuning: Tuning::Router,
            ..model(ModelRef::Local {
                model_id: "b".into(),
            })
        },
    ]
}

/// The models `cause` makes stale, by their log form.
fn stale(before: &LLMSettingsDto, cause: InvalidationCause) -> Vec<String> {
    keys(before)
        .iter()
        .filter(|key| invalidation::matches(key, &cause))
        .map(|key| {
            format!(
                "{}{}",
                key.model,
                if key.tuning == Tuning::Router {
                    " (router)"
                } else {
                    ""
                }
            )
        })
        .collect()
}

fn changed(before: &LLMSettingsDto, change: impl FnOnce(&mut LLMSettingsDto)) -> InvalidationCause {
    let mut after = before.clone();
    change(&mut after);
    InvalidationCause::SettingsChanged {
        previous: Some(Box::new(before.clone())),
        current: Some(Box::new(after)),
    }
}

#[test]
fn what_a_role_resolves_to_unloads_nothing() {
    let before = settings();
    let resolution_only = changed(&before, |s| {
        s.provider = lattice_core::application::contracts::settings::LLMProvider::Ollama;
        s.model = "another".into();
        s.learning_model = Some(ModelRef::Local {
            model_id: "b".into(),
        });
        s.llama_cpp.model = "another".into();
        s.router.model = "another".into();
        s.ollama_utility_model = "another".into();
    });
    assert!(stale(&before, resolution_only).is_empty());
}

#[test]
fn a_models_own_window_drops_only_that_model() {
    let before = settings();
    let cause = changed(&before, |s| {
        s.local_model_configs.get_mut("a").unwrap().context_length = Some(8_704);
    });
    assert_eq!(stale(&before, cause), vec!["local:a"]);
}

#[test]
fn settings_each_client_is_built_from_drop_just_those_clients() {
    let before = settings();
    assert_eq!(
        stale(&before, changed(&before, |s| s.temperature += 0.1)),
        vec![
            "local:a",
            "local:b",
            "ollama:qwen3:8b",
            "llamacpp:qwen3.5-27b",
            "cloud:openai/gpt-x"
        ],
        "sampling is baked into every client but the router's, which has its own"
    );
    assert_eq!(
        stale(&before, changed(&before, |s| s.router.temperature += 0.1)),
        vec!["local:b (router)"]
    );
    assert_eq!(
        stale(
            &before,
            changed(&before, |s| s.ollama_url = "http://elsewhere:11434".into())
        ),
        vec!["ollama:qwen3:8b"]
    );
    assert_eq!(
        stale(
            &before,
            changed(&before, |s| s.llama_cpp.url =
                "http://elsewhere:8080".into())
        ),
        vec!["llamacpp:qwen3.5-27b"]
    );
    assert_eq!(
        stale(
            &before,
            changed(&before, |s| s.local_context_window = Some(16_384))
        ),
        vec!["local:a", "local:b", "local:b (router)"],
        "a server option every local model launches with"
    );
}

#[test]
fn deletions_keys_and_unreadable_settings_drop_what_they_name() {
    let before = settings();
    assert_eq!(
        stale(
            &before,
            InvalidationCause::ModelDeleted {
                model_id: "b".into()
            }
        ),
        vec!["local:b", "local:b (router)"]
    );
    assert_eq!(
        stale(
            &before,
            InvalidationCause::CredentialsChanged {
                provider: CloudProvider::Openai
            }
        ),
        vec!["cloud:openai/gpt-x"]
    );
    assert!(stale(
        &before,
        InvalidationCause::CredentialsChanged {
            provider: CloudProvider::Anthropic
        }
    )
    .is_empty());
    assert_eq!(
        stale(
            &before,
            InvalidationCause::SettingsChanged {
                previous: None,
                current: Some(Box::new(before.clone())),
            }
        )
        .len(),
        keys(&before).len(),
        "nothing to compare against: every model is stale"
    );
}

#[test]
fn changing_only_a_remote_servers_auth_value_drops_only_that_servers_models() {
    use lattice_core::application::ports::llm_port::RemoteServer;
    let before = settings();
    assert_eq!(
        stale(
            &before,
            InvalidationCause::RemoteAuthChanged {
                server: RemoteServer::Ollama
            }
        ),
        vec!["ollama:qwen3:8b"]
    );
    assert_eq!(
        stale(
            &before,
            InvalidationCause::RemoteAuthChanged {
                server: RemoteServer::LlamaCpp
            }
        ),
        vec!["llamacpp:qwen3.5-27b"]
    );
}

#[test]
fn refusals_say_what_is_wrong_with_the_numbers_and_the_fix() {
    use refusal::{no_tools, not_downloaded, window_too_small, Window};
    let message = |error: AppError| match error {
        AppError::InvalidConfig(message)
        | AppError::WindowTooSmall(message)
        | AppError::AiModelsNotInstalled(message) => message,
        other => panic!("unexpected refusal {other:?}"),
    };

    assert_eq!(
        message(window_too_small(
            ModelRole::Learning,
            "Qwen3.5-9B",
            20_480,
            Window::Set(8_704),
        )),
        "Learning work needs a context window of at least 20,480 tokens. Your Learning model, \
         Qwen3.5-9B, is set to 8,704 in Settings → Models & AI → Models & Roles. Set it to 20,480 or more, or choose \
         a larger Learning model."
    );
    assert_eq!(
        message(window_too_small(
            ModelRole::Chat,
            "Ornith-1.5-9B",
            12_000,
            Window::Running(8_192),
        )),
        "This chat needs a context window of at least 12,000 tokens. Ornith-1.5-9B is running \
         with 8,192. Set its context window to 12,000 or more in Settings → Models & AI → Models & Roles, or choose a \
         larger model for this chat."
    );
    assert_eq!(
        message(window_too_small(
            ModelRole::Learning,
            "Qwen3.5-9B",
            300_000,
            Window::Trained(262_144),
        )),
        "Learning work needs a context window of at least 300,000 tokens. Your Learning model, \
         Qwen3.5-9B, was trained for 262,144 tokens. Set its context window to 300,000 or more \
         in Settings → Models & AI → Models & Roles (a stretched window costs some quality), or choose a larger \
         Learning model."
    );
    assert_eq!(
        message(no_tools(ModelRole::Chat, "Ornith-1.5-9B")),
        "Ornith-1.5-9B cannot call tools, and this chat needs them. Choose a tool-capable model \
         for this chat."
    );
    assert_eq!(
        message(not_downloaded(
            ModelRole::Chat,
            ModelOrigin::ChatOverride,
            "ornith-1.5-9b"
        )),
        "This chat is set to ornith-1.5-9b, which is no longer downloaded."
    );
    assert_eq!(
        message(not_downloaded(
            ModelRole::Learning,
            ModelOrigin::LearningRole,
            "ornith-1.5-9b"
        )),
        "Your Learning model, ornith-1.5-9b, is not downloaded any more. Choose one in \
         Settings → Models & AI → Models & Roles."
    );
}

#[test]
fn verifier_refusals_name_the_verifier_role_and_its_fix() {
    use refusal::{no_tools, not_downloaded};
    let message = |error: AppError| match error {
        AppError::InvalidConfig(message) | AppError::AiModelsNotInstalled(message) => message,
        other => panic!("unexpected refusal {other:?}"),
    };
    assert_eq!(
        message(not_downloaded(
            ModelRole::Verifier,
            ModelOrigin::VerifierRole,
            "qwen3.5-27b"
        )),
        "Your Verifier model, qwen3.5-27b, is not downloaded any more. Choose one in \
         Settings → Models & AI → Models & Roles."
    );
    assert_eq!(
        message(no_tools(ModelRole::Verifier, "Qwen3.5-27B")),
        "Qwen3.5-27B cannot call tools, and the verifier audit needs them. Choose a \
         tool-capable model as the Verifier model."
    );
}

#[test]
fn a_learning_shortfall_lasts_until_its_model_serves_a_window_that_covers_it() {
    let instances = LlmInstances::new();
    let model = local_key("Ornith-1.5-9B").model;
    let other = local_key("Qwen3.5-27B").model;
    let shortfall = LearningShortfall {
        model: model.clone(),
        needed: 20_480,
        window: 8_704,
        window_is_saved: true,
    };
    instances.record_learning_shortfall(shortfall.clone());

    instances.learning_window_served(&model, 16_384);
    instances.learning_window_served(&other, 32_768);
    assert_eq!(
        instances.learning_shortfall(),
        Some(shortfall),
        "a window still too small, or another model, leaves it standing"
    );

    instances.learning_window_served(&model, 20_480);
    assert_eq!(instances.learning_shortfall(), None);
}

/// A GPU of `usable` bytes, shared by the servers started on it. A server
/// counts once its load has finished, as the registry counts one only after
/// it has started.
struct MeteredBudget {
    usable: u64,
    running: std::sync::Mutex<u64>,
}

impl MeteredBudget {
    fn footprint(path: &std::path::Path) -> Footprint {
        Footprint {
            weights: std::fs::metadata(path).unwrap().len(),
            cache: GIB,
            state: 0,
            checkpoints: 0,
            compute: 0,
            window: 8_704,
        }
    }

    fn started(&self, path: &std::path::Path) {
        *self.running.lock().unwrap() += Self::footprint(path).total();
    }
}

#[async_trait::async_trait]
impl GpuBudget for MeteredBudget {
    async fn admission(&self, path: &std::path::Path, _: LocalServerOptions) -> Admission {
        let needed = Self::footprint(path);
        let spare = self.usable.saturating_sub(*self.running.lock().unwrap());
        if needed.total() <= spare {
            Admission::Fits { needed, spare }
        } else {
            Admission::Short { needed, spare }
        }
    }
    async fn server_admission(&self, config: &SidecarConfig) -> Admission {
        self.admission(&config.model_path, LocalServerOptions::default())
            .await
    }
    async fn context_fit(&self, _: &std::path::Path) -> crate::llm::instances::ContextFit {
        crate::llm::instances::ContextFit::default()
    }
    fn trained_window(&self, _: &std::path::Path) -> Option<u32> {
        None
    }
}

/// Start `local` for the chat `title` on `budget`, taking a while to start
/// as a real server does.
async fn start_metered(
    instances: &LlmInstances,
    budget: &MeteredBudget,
    local: &LocalModel,
    title: &str,
    starts: &AtomicUsize,
) -> Result<Acquired> {
    const STARTUP: std::time::Duration = std::time::Duration::from_millis(20);
    instances
        .acquire(
            Acquire {
                key: local_key(&local.name),
                epoch: instances.epoch(),
                holder: Some(chat_holder(title)),
                local: Some(local),
                role: ModelRole::Chat,
            },
            budget,
            || async {
                starts.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(STARTUP).await;
                budget.started(&local.path);
                Ok(on_gpu(&local.name, &Arc::new(AtomicBool::new(false))))
            },
        )
        .await
}

#[tokio::test]
async fn two_models_loading_at_once_are_admitted_one_after_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let (large, small) = (
        local_model(&dir, "Qwen3.5-27B", 15 * GIB),
        local_model(&dir, "Ornith-1.5-9B", 6 * GIB),
    );
    let instances = LlmInstances::new();
    let budget = MeteredBudget {
        usable: 20 * GIB,
        running: std::sync::Mutex::new(0),
    };
    let (large_starts, small_starts) = (AtomicUsize::new(0), AtomicUsize::new(0));

    let (first, second, other) = tokio::join!(
        start_metered(&instances, &budget, &large, "Research notes", &large_starts),
        start_metered(&instances, &budget, &large, "Second tab", &large_starts),
        start_metered(&instances, &budget, &small, "Other chat", &small_starts),
    );

    // One load for one key, however many ask for it at once.
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(large_starts.load(Ordering::SeqCst), 1);
    assert_eq!(first.instance_id, second.instance_id);
    // The other model does not fit beside the first, which is in use, so
    // nothing is unloaded for it; it still starts, and its own load says
    // whether the memory was there.
    other.expect("a model that may not fit still starts");
    assert_eq!(small_starts.load(Ordering::SeqCst), 1);
    let loaded: Vec<_> = instances.snapshot().into_iter().map(|m| m.model).collect();
    assert!(
        loaded.contains(&local_key("Qwen3.5-27B").model),
        "{loaded:?}"
    );
}

/// Whether a projector was on disk when a server started is not a setting:
/// an unrelated save leaves a server that sees in place. The Vision switch is
/// one: turning it off or on reloads the model's server.
#[test]
fn a_finished_projector_is_not_a_setting_but_the_vision_switch_is() {
    use crate::llm::engine::factory::LocalServerOptions;
    let before = settings();
    let local = keys(&before).swap_remove(0);
    let seeing = ModelKey {
        launch: local.launch.map(|launch| LocalServerOptions {
            projector_ready: true,
            ..launch
        }),
        ..local
    };
    let unrelated = changed(&before, |s| {
        s.provider = lattice_core::application::contracts::settings::LLMProvider::Ollama;
    });
    assert!(!invalidation::matches(&seeing, &unrelated));
    let switched_off = changed(&before, |s| {
        if let Some(config) = s.local_model_configs.get_mut("a") {
            config.vision = Some(false);
        }
    });
    assert!(invalidation::matches(&seeing, &switched_off));

    // Switching it back on reloads the text-only server too.
    let mut off = before.clone();
    if let Some(config) = off.local_model_configs.get_mut("a") {
        config.vision = Some(false);
    }
    let blind = keys(&off).swap_remove(0);
    let switched_on = changed(&off, |s| {
        if let Some(config) = s.local_model_configs.get_mut("a") {
            config.vision = None;
        }
    });
    assert!(invalidation::matches(&blind, &switched_on));
}

/// A window is baked into its client, so changing the one chosen for a model
/// reloads that model, and nothing else.
#[test]
fn a_chosen_window_reloads_its_model_and_no_other() {
    use lattice_core::application::contracts::settings::ModelWindowDto;
    use lattice_core::domain::models::model_ref::CloudProvider;
    let cloud = |model: &str| ModelRef::Cloud {
        provider: CloudProvider::Anthropic,
        model: model.into(),
    };
    let key = |model: ModelRef| ModelKey {
        model,
        launch: None,
        tuning: Tuning::Standard,
    };
    let chosen = changed(&settings(), |s| {
        s.model_windows.insert(
            cloud("claude-haiku-5-5").to_string(),
            ModelWindowDto {
                context_window: Some(64_000),
                max_output_tokens: None,
            },
        );
    });
    assert!(invalidation::matches(
        &key(cloud("claude-haiku-5-5")),
        &chosen
    ));
    assert!(!invalidation::matches(
        &key(cloud("claude-opus-5-5")),
        &chosen
    ));
}

/// An Ollama client asks for its window as `num_ctx` on every request, so a
/// new one cannot wait for the client to go.
#[test]
fn a_changed_window_reloads_an_ollama_client() {
    let key = ModelKey {
        model: ModelRef::Ollama {
            model: "qwen:27b".into(),
        },
        launch: None,
        tuning: Tuning::Standard,
    };
    let changed_window = changed(&settings(), |s| s.context_window = 32_768);
    assert!(invalidation::matches(&key, &changed_window));
}

#[tokio::test]
async fn unload_local_model_drops_idle_instance_and_refuses_busy_instance() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "local-one", 7 * GIB);
    let instances = LlmInstances::new();
    let budget =
        FakeBudget::until_unloaded(Arc::new(AtomicBool::new(false)), |_| Admission::Fits {
            needed: Footprint {
                weights: 5 * GIB,
                cache: GIB,
                state: 0,
                checkpoints: 0,
                compute: 0,
                window: 8_704,
            },
            spare: 4 * GIB,
        });

    // Not loaded yet: no-op returning false.
    assert!(!instances.unload_local_model(&local.name).unwrap());

    // Acquire with a holder -> busy: unload fails and names holder, keeping model loaded.
    let unloaded = Arc::new(AtomicBool::new(false));
    let held = acquire_local(
        &instances,
        &budget,
        &local,
        Some(Holder {
            role: ModelRole::Learning,
            work: "Writing Quiz".to_owned(),
        }),
        &unloaded,
    )
    .await
    .unwrap()
    .into_port();

    let err = instances.unload_local_model(&local.name).unwrap_err();
    assert!(err.to_string().contains("learning: Writing Quiz"), "{err}");
    assert!(!unloaded.load(Ordering::SeqCst));
    assert_eq!(instances.snapshot().len(), 1);

    // Drop holder -> idle: unload succeeds and drops the server instance.
    drop(held);
    assert!(instances.unload_local_model(&local.name).unwrap());
    assert!(unloaded.load(Ordering::SeqCst));
    assert!(instances.snapshot().is_empty());

    // Unloading again is a no-op returning false.
    assert!(!instances.unload_local_model(&local.name).unwrap());
}

#[tokio::test]
async fn get_loaded_matches_exact_key_until_unloaded_or_retired() {
    let dir = tempfile::tempdir().unwrap();
    let local = local_model(&dir, "ornith", 1_000);
    let key = local_key("ornith");
    let instances = LlmInstances::new();
    let budget = FakeBudget::always(fits());
    let unloaded = Arc::new(AtomicBool::new(false));
    assert!(instances.get_loaded(&key, None).is_none());

    let idle = acquire_local(&instances, &budget, &local, None, &unloaded)
        .await
        .unwrap();
    assert!(instances.get_loaded(&key, None).is_some());
    assert!(instances.get_loaded(&local_key("another"), None).is_none());

    // A different launch profile (e.g. a newly downloaded vision projector)
    // must not match the text-only entry: unprompted work would otherwise
    // think the key is loaded and spawn a second local server.
    let mut with_projector = key.clone();
    if let Some(launch) = with_projector.launch.as_mut() {
        launch.projector_ready = !launch.projector_ready;
    }
    assert!(
        instances.get_loaded(&with_projector, None).is_none(),
        "a changed launch profile needs a new server and must not match"
    );

    drop(idle);
    assert!(instances.unload_local_model("ornith").unwrap());
    assert!(instances.get_loaded(&key, None).is_none());

    let pinned = acquire_local(
        &instances,
        &budget,
        &local,
        Some(chat_holder("Notes")),
        &unloaded,
    )
    .await
    .unwrap();
    instances.pool.invalidate(|_| true);
    assert_eq!(instances.snapshot().len(), 1, "still pinned by its chat");
    assert!(
        instances.get_loaded(&key, None).is_none(),
        "asking for it again would start another server"
    );
    drop(pinned);
}

#[test]
fn loaded_llm_gpu_bytes_respects_dedicated_gpu_and_slot_buffers() {
    // Build a minimal hybrid-attention GGUF header (recurrent state + checkpoints)
    // so `for_dedicated_gpu()` (ctx_checkpoints = 0) and `slots` visibly change
    // `resident_bytes_of` and therefore `LoadedLlm::gpu_bytes`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hybrid.gguf");
    let mut bytes = Vec::new();
    let push_str = |buf: &mut Vec<u8>, s: &str| {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    };
    let push_u32 = |buf: &mut Vec<u8>, k: &str, v: u32| {
        push_str(buf, k);
        buf.extend_from_slice(&4u32.to_le_bytes()); // UINT32
        buf.extend_from_slice(&v.to_le_bytes());
    };
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes()); // 0 tensors
    bytes.extend_from_slice(&14u64.to_le_bytes()); // 14 kvs
    push_str(&mut bytes, "general.architecture");
    bytes.extend_from_slice(&8u32.to_le_bytes()); // STRING
    push_str(&mut bytes, "qwen35");
    push_u32(&mut bytes, "qwen35.block_count", 32);
    push_u32(&mut bytes, "qwen35.context_length", 32_768);
    push_u32(&mut bytes, "qwen35.embedding_length", 4096);
    push_u32(&mut bytes, "qwen35.feed_forward_length", 12_288);
    push_u32(&mut bytes, "qwen35.attention.head_count", 16);
    push_u32(&mut bytes, "qwen35.attention.head_count_kv", 4);
    push_u32(&mut bytes, "qwen35.attention.key_length", 256);
    push_u32(&mut bytes, "qwen35.attention.value_length", 256);
    push_u32(&mut bytes, "qwen35.full_attention_interval", 4);
    push_u32(&mut bytes, "qwen35.ssm.conv_kernel", 4);
    push_u32(&mut bytes, "qwen35.ssm.state_size", 128);
    push_u32(&mut bytes, "qwen35.ssm.group_count", 16);
    push_u32(&mut bytes, "qwen35.ssm.inner_size", 4096);
    std::fs::write(&path, &bytes).unwrap();

    let local = LocalModel {
        name: "hybrid".into(),
        path: path.clone(),
    };
    let model_ref = ModelRef::Local {
        model_id: "hybrid".into(),
    };

    let make = |buffers: ServerBuffers| {
        LoadedLlm::new(
            CreatedLlm {
                llm: Arc::new(FakeLlm {
                    name: "hybrid".into(),
                    unloaded: Arc::new(AtomicBool::new(false)),
                    _server: None,
                }),
                server: Some(ServerFacts {
                    context_size: 8_192,
                    n_gpu_layers: 99,
                    buffers,
                    degraded: None,
                    exit: None,
                }),
            },
            &model_ref,
            Some(&local),
        )
        .gpu_bytes
        .unwrap()
    };

    let unified_4_slots = make(ServerBuffers::chat(false));
    let dedicated_4_slots = make(ServerBuffers::chat(false).for_dedicated_gpu());
    let unified_1_slot = make(ServerBuffers {
        slots: Some(1),
        ..ServerBuffers::chat(false)
    });

    assert!(
        dedicated_4_slots < unified_4_slots,
        "dedicated GPU excludes host-RAM prompt checkpoints ({dedicated_4_slots} vs {unified_4_slots})"
    );
    assert!(
        unified_1_slot < unified_4_slots,
        "single-slot server accounts less recurrent/checkpoint state ({unified_1_slot} vs {unified_4_slots})"
    );
    assert_eq!(
        dedicated_4_slots,
        resident_bytes_of(&path, 8_192, ServerBuffers::chat(false).for_dedicated_gpu())
    );
}
