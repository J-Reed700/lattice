use lattice_core::application::ports::{
    BackendTelemetry as _, CompletionPort as _, TokenCounting as _,
};

use super::*;
use crate::llama_server::ServerTokenizer;
use crate::llm::backend::{ModelBackend, Progress};
use crate::llm::fitting::{Fitted, OutputLimits, PortBackend, Sent, Thinking};
use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse, InferencePriority, ServedTiming,
};
use lattice_core::application::services::model_contract::legacy;
use lattice_core::domain::models::vision::VisionGeometry;
use lattice_core::shared::runtime::jobs::{RankScope, RankTicket};
use parking_lot::Mutex as SyncMutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn ask(priority: InferencePriority, tokens: usize) -> AdmissionRequest {
    AdmissionRequest {
        priority,
        tokens,
        cache_key: None,
        rank: None,
    }
}

fn keyed(key: &str) -> AdmissionRequest {
    AdmissionRequest {
        priority: InferencePriority::Interactive,
        tokens: 10,
        cache_key: Some(key.to_string()),
        rank: None,
    }
}

/// Let spawned waiters reach the queue.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Queue `requests` in order behind a held slot, release it, and return the
/// order they were admitted in.
async fn admission_order(
    scheduler: &Arc<InferenceScheduler>,
    requests: Vec<(&'static str, AdmissionRequest)>,
) -> Vec<&'static str> {
    let blocker = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let order = Arc::new(SyncMutex::new(Vec::new()));
    let mut waiters = Vec::new();
    for (name, request) in requests {
        let scheduler = Arc::clone(scheduler);
        let order = Arc::clone(&order);
        waiters.push(tokio::spawn(async move {
            let permit = scheduler.admit(request, None).await.unwrap();
            order.lock().push(name);
            drop(permit);
        }));
        settle().await;
    }
    drop(blocker);
    for waiter in waiters {
        waiter.await.unwrap();
    }
    let order = order.lock().clone();
    order
}

#[tokio::test]
async fn higher_priorities_are_admitted_first_and_equal_ones_in_arrival_order() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let order = admission_order(
        &scheduler,
        vec![
            ("lesson", ask(InferencePriority::Background, 1)),
            ("summary", ask(InferencePriority::Maintenance, 1)),
            ("judge-1", ask(InferencePriority::Verification, 1)),
            ("chat", ask(InferencePriority::Interactive, 1)),
            ("judge-2", ask(InferencePriority::Verification, 1)),
        ],
    )
    .await;
    assert_eq!(order, ["chat", "judge-1", "judge-2", "summary", "lesson"]);
}

#[tokio::test]
async fn background_work_never_takes_the_slot_kept_for_an_interactive_turn() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(3),
    ));
    let first = scheduler
        .admit(ask(InferencePriority::Maintenance, 1), None)
        .await
        .unwrap();
    let second = scheduler
        .admit(ask(InferencePriority::Background, 1), None)
        .await
        .unwrap();

    // One slot is free, and it is the interactive one.
    let third = {
        let scheduler = Arc::clone(&scheduler);
        tokio::spawn(async move {
            scheduler
                .admit(ask(InferencePriority::Verification, 1), None)
                .await
                .map(|_| ())
        })
    };
    settle().await;
    assert!(
        !third.is_finished(),
        "verification must wait for a non-reserved slot"
    );
    assert_eq!(scheduler.queued(), 1);

    let turn = tokio::time::timeout(
        Duration::from_secs(1),
        scheduler.admit(ask(InferencePriority::Interactive, 1), None),
    )
    .await
    .expect("the reserved slot admits an interactive turn at once")
    .unwrap();

    // Two free slots again: one for the queued check, one still reserved.
    drop(turn);
    drop(first);
    tokio::time::timeout(Duration::from_secs(1), third)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(second);
}

#[tokio::test]
async fn a_single_slot_backend_reserves_nothing() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(1, 8_192),
    ));
    tokio::time::timeout(
        Duration::from_secs(1),
        scheduler.admit(ask(InferencePriority::Background, 100), None),
    )
    .await
    .expect("one slot is never held back from background work")
    .unwrap();
}

#[tokio::test]
async fn requests_share_the_window_and_one_alone_is_always_admitted() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(4, 1_000),
    ));
    let large = scheduler
        .admit(ask(InferencePriority::Interactive, 700), None)
        .await
        .unwrap();
    let small = scheduler
        .admit(ask(InferencePriority::Interactive, 300), None)
        .await
        .unwrap();

    // Slots are free, but the window is not.
    let over = {
        let scheduler = Arc::clone(&scheduler);
        tokio::spawn(async move {
            scheduler
                .admit(ask(InferencePriority::Interactive, 1), None)
                .await
                .map(|_| ())
        })
    };
    settle().await;
    assert!(!over.is_finished(), "a full window admits nothing more");

    drop(small);
    tokio::time::timeout(Duration::from_secs(1), over)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(large);

    // Larger than the whole window, with nothing else in flight: it runs and
    // the server decides, rather than waiting here forever.
    tokio::time::timeout(
        Duration::from_secs(1),
        scheduler.admit(ask(InferencePriority::Background, 50_000), None),
    )
    .await
    .expect("a request alone is always admitted")
    .unwrap();
}

#[tokio::test]
async fn a_request_cancelled_while_queued_leaves_the_queue_with_an_error() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let held = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let waiting = {
        let scheduler = Arc::clone(&scheduler);
        let cancel = cancel.clone();
        tokio::spawn(async move {
            scheduler
                .admit(ask(InferencePriority::Interactive, 1), Some(&cancel))
                .await
                .map(|_| ())
        })
    };
    settle().await;
    assert_eq!(scheduler.queued(), 1);

    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(AppError::Cancelled(_))), "{result:?}");
    assert_eq!(
        scheduler.queued(),
        0,
        "the cancelled request left the queue"
    );

    // Its place did not leak: the next request takes the slot when it frees.
    drop(held);
    tokio::time::timeout(
        Duration::from_secs(1),
        scheduler.admit(ask(InferencePriority::Background, 1), None),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn a_dropped_waiter_gives_back_its_place() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let held = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let timed_out = tokio::time::timeout(
        Duration::from_millis(20),
        scheduler.admit(ask(InferencePriority::Interactive, 1), None),
    )
    .await;
    assert!(timed_out.is_err());
    assert_eq!(scheduler.queued(), 0);
    drop(held);
    tokio::time::timeout(
        Duration::from_secs(1),
        scheduler.admit(ask(InferencePriority::Background, 1), None),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn background_work_waits_for_a_held_conversation_on_its_one_slot() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(1, 100_000),
    ));
    drop(scheduler.admit(keyed("turn"), None).await.unwrap());
    let hold = scheduler.hold("turn");
    let waiting = {
        let scheduler = Arc::clone(&scheduler);
        tokio::spawn(async move {
            scheduler
                .admit(ask(InferencePriority::Verification, 10), None)
                .await
                .map(drop)
        })
    };
    settle().await;
    assert_eq!(
        scheduler.queued(),
        1,
        "the check waits while the turn holds"
    );
    drop(scheduler.admit(keyed("turn"), None).await.unwrap());
    assert_eq!(scheduler.queued(), 1, "the turn's own requests run");
    drop(hold);
    waiting.await.unwrap().unwrap();
}

#[tokio::test]
async fn background_work_takes_another_slot_than_a_held_conversation() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(3, 100_000),
    ));
    let first = scheduler.admit(keyed("turn"), None).await.unwrap();
    let held_slot = first.slot().unwrap();
    drop(first);
    let _hold = scheduler.hold("turn");
    for _ in 0..3 {
        let check = scheduler
            .admit(ask(InferencePriority::Verification, 10), None)
            .await
            .unwrap();
        assert_ne!(check.slot(), Some(held_slot));
    }
}

#[tokio::test]
async fn a_conversation_returns_to_the_slot_that_holds_its_prefix() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(4, 100_000),
    ));
    let first = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    let other = scheduler
        .admit(keyed("conversation-b"), None)
        .await
        .unwrap();
    let a_slot = first.slot().unwrap();
    let b_slot = other.slot().unwrap();
    assert_ne!(a_slot, b_slot);
    drop(first);
    drop(other);

    // An unkeyed request does not evict either conversation's slot while a
    // slot nobody owns is free.
    let unkeyed = scheduler
        .admit(ask(InferencePriority::Interactive, 10), None)
        .await
        .unwrap();
    assert!(![a_slot, b_slot].contains(&unkeyed.slot().unwrap()));
    drop(unkeyed);

    let again = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    assert_eq!(again.slot(), Some(a_slot));
    let b_again = scheduler
        .admit(keyed("conversation-b"), None)
        .await
        .unwrap();
    assert_eq!(b_again.slot(), Some(b_slot));
}

#[tokio::test]
async fn a_busy_affine_slot_falls_back_to_the_lowest_free_one() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(3, 100_000),
    ));
    let running = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    assert_eq!(running.slot(), Some(0));
    let second = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    assert_eq!(second.slot(), Some(1));
}

#[tokio::test]
async fn unkeyed_utility_calls_reuse_one_slot_and_preserve_conversation_prefixes() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(4, 100_000),
    ));

    // Turn 1: Intent classifier (unkeyed) runs before the chat turn.
    let intent_1 = scheduler
        .admit(ask(InferencePriority::Interactive, 10), None)
        .await
        .unwrap();
    let utility_slot = intent_1.slot().unwrap();
    drop(intent_1);

    // Turn 1: Chat turn picks a fresh slot rather than overwriting utility_slot
    // or colliding with subsequent utility calls.
    let chat_1 = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    let chat_slot = chat_1.slot().unwrap();
    assert_ne!(chat_slot, utility_slot);
    drop(chat_1);

    // Turn 2: Intent classifier + HyDE (both unkeyed) reuse utility_slot,
    // leaving chat_slot's KV prefix intact.
    let intent_2 = scheduler
        .admit(ask(InferencePriority::Interactive, 10), None)
        .await
        .unwrap();
    assert_eq!(intent_2.slot(), Some(utility_slot));
    drop(intent_2);

    let hyde_2 = scheduler
        .admit(ask(InferencePriority::Interactive, 10), None)
        .await
        .unwrap();
    assert_eq!(hyde_2.slot(), Some(utility_slot));
    drop(hyde_2);

    // Turn 2: Chat turn returns to its preserved slot.
    let chat_2 = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    assert_eq!(chat_2.slot(), Some(chat_slot));
}

#[tokio::test]
async fn full_slots_evict_the_least_recently_used_conversation() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(2, 100_000),
    ));

    let a = scheduler.admit(keyed("conv-a"), None).await.unwrap();
    let a_slot = a.slot().unwrap();
    drop(a);

    let b = scheduler.admit(keyed("conv-b"), None).await.unwrap();
    let b_slot = b.slot().unwrap();
    drop(b);

    // Touch conv-a again so conv-b becomes the least-recently-used slot.
    let a_again = scheduler.admit(keyed("conv-a"), None).await.unwrap();
    assert_eq!(a_again.slot(), Some(a_slot));
    drop(a_again);

    // A third conversation must evict conv-b (LRU), not conv-a (slot 0).
    let c = scheduler.admit(keyed("conv-c"), None).await.unwrap();
    assert_eq!(c.slot(), Some(b_slot));
}

#[tokio::test]
async fn backends_without_slots_send_no_slot() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(2),
    ));
    let permit = scheduler
        .admit(keyed("conversation-a"), None)
        .await
        .unwrap();
    assert_eq!(permit.slot(), None);
}

/// Ollama's former semaphore admitted `RECALL_OLLAMA_MAX_CONCURRENCY`
/// requests at once. The scheduler is that bound now.
#[tokio::test]
async fn an_ollama_backend_runs_no_more_than_its_configured_concurrency() {
    let schedulers = registry::SchedulerRegistry::default();
    let scheduler = schedulers.ollama("http://ollama.test:11434", 2);
    let first = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let second = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let third = tokio::time::timeout(
        Duration::from_millis(50),
        scheduler.admit(ask(InferencePriority::Interactive, 1), None),
    )
    .await;
    assert!(third.is_err(), "a third request waits for a slot");
    drop((first, second));

    let same = schedulers.ollama("http://ollama.test:11434", 2);
    assert!(
        Arc::ptr_eq(&scheduler, &same),
        "every role on one endpoint queues in one place"
    );
}

#[test]
fn the_estimate_learns_the_backends_ratio_from_reported_usage() {
    let estimator = TokenEstimator::default();
    assert_eq!(estimator.chars_per_token(), 4.0);

    // Dense text: 3 000 characters the server read as 1 000 tokens.
    for _ in 0..30 {
        estimator.observe(3_000, 1_000);
    }
    let ratio = estimator.chars_per_token();
    assert!((ratio - 3.0).abs() < 0.05, "{ratio}");

    // Nonsense is clamped, and tiny prompts (mostly template) are ignored.
    estimator.observe(100_000, 100);
    assert!(estimator.chars_per_token() <= 6.0);
    let before = estimator.chars_per_token();
    estimator.observe(10, 5);
    assert_eq!(estimator.chars_per_token(), before);
}

/// About 8.5k prompt tokens read in 10 s and 1,130 answer tokens written in
/// 100 s: 850 and 11.3 tokens a second.
fn logged_run() -> ServedTiming {
    ServedTiming {
        prompt_tokens: 8_500,
        prompt_seconds: 10.0,
        output_tokens: 1_130,
        output_seconds: 100.0,
    }
}

#[test]
fn the_pace_learns_each_rate_from_reported_timing() {
    let pace = PaceEstimator::default();
    assert_eq!(pace.pace(), None);

    // An answer too short to measure leaves the output rate, and so the
    // pace, unknown.
    pace.observe(&ServedTiming {
        output_tokens: 10,
        output_seconds: 1.0,
        ..logged_run()
    });
    assert_eq!(pace.pace(), None);
    pace.observe(&logged_run());
    let measured = pace.pace().unwrap();
    assert!((measured.prompt_tokens_per_second - 850.0).abs() < 1e-9);
    assert!((measured.output_tokens_per_second - 11.3).abs() < 1e-9);

    // A new rate moves the average toward it.
    for _ in 0..40 {
        pace.observe(&ServedTiming {
            prompt_tokens: 4_000,
            prompt_seconds: 10.0,
            output_tokens: 2_000,
            output_seconds: 100.0,
        });
    }
    let moved = pace.pace().unwrap();
    assert!((moved.prompt_tokens_per_second - 400.0).abs() < 1.0);
    assert!((moved.output_tokens_per_second - 20.0).abs() < 0.1);

    // A cache hit's last few tokens, a one-word answer, or a side the
    // backend did not time change nothing.
    pace.observe(&ServedTiming {
        prompt_tokens: 12,
        prompt_seconds: 0.001,
        output_tokens: 5,
        output_seconds: 0.5,
    });
    pace.observe(&ServedTiming {
        prompt_seconds: 0.0,
        output_seconds: 0.0,
        ..logged_run()
    });
    assert_eq!(pace.pace(), Some(moved));
}

/// A model whose every answer reports `timing`.
struct TimedModel(ServedTiming);

#[async_trait]
impl lattice_core::application::ports::CompletionPort for TimedModel {
    async fn complete(
        &self,
        _request: &CompletionRequest,
    ) -> lattice_core::shared::error::Result<CompletionResponse> {
        Ok(CompletionResponse {
            timing: Some(self.0),
            ..CompletionResponse::from_text("ok")
        })
    }

    async fn is_ready(&self) -> lattice_core::shared::error::Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for TimedModel {
    fn model_name(&self) -> &str {
        "timed"
    }

    fn max_context_tokens(&self) -> usize {
        8_192
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for TimedModel {}

impl lattice_core::application::ports::BackendTelemetry for TimedModel {}

impl lattice_core::application::ports::PromptCacheControl for TimedModel {}

#[tokio::test]
async fn a_scheduled_backend_measures_its_pace_from_its_own_answers() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let llm = ScheduledLlm::new(
        Arc::new(PortBackend(Arc::new(TimedModel(logged_run())))),
        scheduler,
    );
    assert_eq!(llm.pace(), None, "nothing is asked of the server");
    llm.complete(&request("hi", None)).await.unwrap();
    let pace = llm.pace().unwrap();
    assert!((pace.prompt_tokens_per_second - 850.0).abs() < 1e-9);
    assert!((pace.output_tokens_per_second - 11.3).abs() < 1e-9);
}

#[test]
fn props_give_slots_and_the_shared_window() {
    let props = serde_json::json!({
        "total_slots": 4,
        "default_generation_settings": {"n_ctx": 16384}
    });
    assert_eq!(registry::parse_props(&props), Some((4, Some(16_384))));
    assert_eq!(
        registry::parse_props(&serde_json::json!({"total_slots": 1})),
        Some((1, None))
    );
    assert_eq!(
        registry::parse_props(&serde_json::json!({"model": "x"})),
        None
    );
}

/// A model that records what reached it and waits until released.
struct GatedModel {
    started: AtomicUsize,
    gate: tokio::sync::Semaphore,
    seen: SyncMutex<Vec<Sent>>,
}

impl GatedModel {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            started: AtomicUsize::new(0),
            gate: tokio::sync::Semaphore::new(0),
            seen: SyncMutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl ModelBackend for GatedModel {
    fn model_name(&self) -> &str {
        "gated"
    }
    fn provider_name(&self) -> &str {
        "gated"
    }
    fn window(&self) -> usize {
        8_192
    }
    fn thinking(&self, _request: &CompletionRequest) -> Thinking {
        Thinking::Off
    }
    fn output_limits(&self) -> OutputLimits {
        OutputLimits::of(None)
    }
    fn supports_tool_calling(&self) -> bool {
        false
    }
    fn vision(&self) -> Option<VisionGeometry> {
        None
    }
    fn keeps_read_prompts(&self) -> bool {
        false
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
    fn is_alive(&self) -> bool {
        true
    }
    async fn is_ready(&self) -> lattice_core::shared::error::Result<bool> {
        Ok(true)
    }
    async fn send(
        &self,
        fitted: &Fitted<'_>,
        _progress: Progress<'_>,
    ) -> lattice_core::shared::error::Result<CompletionResponse> {
        self.started.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().push(fitted.sent());
        let _released = self.gate.acquire().await.unwrap();
        Ok(CompletionResponse {
            text: "ok".into(),
            input_tokens: 1_000,
            finish_reason: "stop".into(),
            ..Default::default()
        })
    }
}

fn request(text: &str, cancel: Option<CancellationToken>) -> CompletionRequest {
    legacy::completion(legacy::Completion {
        input: vec![CompletionInput::Message {
            role: "user".into(),
            content: text.into(),
        }],
        priority: InferencePriority::Interactive,
        cancel,
        cache_key: Some("conversation".into()),
        ..Default::default()
    })
}

#[tokio::test]
async fn a_request_cancelled_in_flight_is_aborted_and_frees_its_slot() {
    let model = GatedModel::new();
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(1, 100_000),
    ));
    let llm = Arc::new(ScheduledLlm::new(model.clone(), Arc::clone(&scheduler)));
    let cancel = CancellationToken::new();
    let running = {
        let llm = Arc::clone(&llm);
        let cancel = cancel.clone();
        tokio::spawn(async move { llm.complete(&request("first", Some(cancel))).await })
    };
    while model.started.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), running)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(result, Err(AppError::Cancelled(_))), "{result:?}");

    // The aborted call gave its only slot back.
    model.gate.add_permits(1);
    tokio::time::timeout(Duration::from_secs(1), llm.complete(&request("next", None)))
        .await
        .expect("the slot was released")
        .unwrap();
}

#[tokio::test]
async fn an_admitted_request_reaches_the_backend_pinned_to_its_slot() {
    let model = GatedModel::new();
    model.gate.add_permits(10);
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(2, 100_000),
    ));
    let llm = ScheduledLlm::new(model.clone(), scheduler);
    llm.complete(&request(&"x".repeat(5_000), None))
        .await
        .unwrap();
    let seen = model.seen.lock().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].slot, Some(0));
    assert_eq!(seen[0].request.cache_key.as_deref(), Some("conversation"));

    // 5 000 characters reported as 1 000 tokens moves the estimate off four.
    assert!(llm.chars_per_token() > 4.0, "{}", llm.chars_per_token());
    assert_eq!(
        llm.count_tokens_exact("abcd").await.unwrap(),
        llm.count_tokens("abcd")
    );
    assert!(!llm.counts_tokens_exactly());
}

#[tokio::test]
async fn a_call_queues_behind_a_busy_slot() {
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let llm = ScheduledLlm::new(model, Arc::clone(&scheduler));
    let held = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let waiting = tokio::time::timeout(
        Duration::from_millis(50),
        llm.complete(&request("hi", None)),
    )
    .await;
    assert!(waiting.is_err(), "the call waits for the slot");
    drop(held);
    assert_eq!(llm.complete(&request("hi", None)).await.unwrap().text, "ok");
}

fn scheduled(model: Arc<GatedModel>) -> ScheduledLlm {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    ScheduledLlm::new(model, scheduler)
}

/// Whatever backend is behind the port, nothing whose prompt alone fills its
/// configured window is queued or sent.
#[tokio::test]
async fn a_request_the_configured_window_cannot_hold_never_reaches_the_backend() {
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let llm = scheduled(model.clone());
    // About 10 000 tokens by the estimate, in the model's 8 192-token window.
    let full = llm
        .complete(&request(&"x".repeat(40_000), None))
        .await
        .unwrap_err();
    assert!(
        matches!(full, AppError::PromptExceedsWindow { window: 8_192, .. }),
        "{full}"
    );
    let told = full.to_string();
    for expected in [
        "(estimated)",
        "leaves no room for an answer",
        "configured context window is 8192",
    ] {
        assert!(told.contains(expected), "{told}");
    }
    assert!(model.seen.lock().is_empty(), "nothing reached the backend");
}

/// The lesson check seen in production: a caller sized its answer to the
/// room its own count of the prompt left, the gate counts the prompt a few
/// tokens higher, and the request is sent with its answer cut to the room
/// left instead of being refused.
#[tokio::test]
async fn an_answer_larger_than_the_room_left_is_cut_to_fit_not_refused() {
    let model = GatedModel::new();
    model.gate.add_permits(2);
    let llm = scheduled(model.clone());
    // "user" and 31 564 characters: 7 892 tokens by the estimate and 24 of
    // framing, 276 left.
    let prompt = "x".repeat(31_564);
    let mut capped = request(&prompt, None);
    *legacy::says(&mut capped).max_output_tokens = Some(302);
    llm.complete(&capped).await.unwrap();
    // An answer the room holds is sent as asked.
    let mut capped = request(&prompt, None);
    *legacy::says(&mut capped).max_output_tokens = Some(256);
    llm.complete(&capped).await.unwrap();
    let seen = model.seen.lock();
    assert_eq!(
        seen[0].request.max_output_tokens(),
        Some(302),
        "the caller's cap is not rewritten"
    );
    assert_eq!(seen[0].ceiling, Some(276));
    assert_eq!(seen[1].ceiling, Some(256));
}

/// A server's own count sizes the room, and the request says it was counted.
#[tokio::test]
async fn an_exact_count_sizes_the_room_the_backend_is_told() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "tokens": vec![1; 3_000] })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    // About 10 000 tokens by the estimate; the server counts 3 000, plus the
    // template's framing for one message and the answer's opening.
    let mut capped = request(&"x".repeat(40_000), None);
    *legacy::says(&mut capped).max_output_tokens = Some(6_000);
    llm.complete(&capped).await.unwrap();
    let seen = model.seen.lock();
    assert!(seen[0].size.counted_exactly);
    assert_eq!(seen[0].size.prompt_tokens, 3_000 + 8 + 16);
    assert_eq!(seen[0].room, 8_192 - 3_024);
    assert_eq!(seen[0].ceiling, Some(5_168));
}

/// A prompt the margined estimate plainly fits is not worth a round trip.
#[tokio::test]
async fn a_small_prompt_is_not_counted_by_the_server() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "tokens": [1] })),
        )
        .expect(0)
        .mount(&server)
        .await;
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    let mut capped = request("hello", None);
    *legacy::says(&mut capped).max_output_tokens = Some(512);
    llm.complete(&capped).await.unwrap();
    let seen = model.seen.lock();
    assert!(!seen[0].size.counted_exactly);
    assert!(seen[0].room > 512);
    assert_eq!(seen[0].ceiling, Some(512));
}

/// The estimate never refuses what the backend's own tokenizer says fits.
#[tokio::test]
async fn an_exact_count_decides_before_a_request_is_refused() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "tokens": vec![1; 3_000] })),
        )
        .expect(1)
        .mount(&server)
        .await;
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    // About 10 000 tokens by the estimate; the server counts 3 000.
    llm.complete(&request(&"x".repeat(40_000), None))
        .await
        .unwrap();
    assert_eq!(model.seen.lock().len(), 1);
}

/// A model with an 8,192-token window behind a tokenizer that answers
/// `tokens`, or does not exist, sizing a request that asks `asked` tokens of
/// answer. What the backend was sent, or the refusal.
async fn measured(tokens: Option<usize>, content: &str, asked: Option<u32>) -> Result<Sent> {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let reply = match tokens {
        Some(tokens) => {
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"tokens": vec![1; tokens]}))
        }
        None => ResponseTemplate::new(404),
    };
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(reply)
        .mount(&server)
        .await;
    let model = GatedModel::new();
    model.gate.add_permits(1);
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    let mut capped = request(content, None);
    *legacy::says(&mut capped).max_output_tokens = asked;
    llm.complete(&capped).await?;
    let sent = model.seen.lock()[0].clone();
    Ok(sent)
}

#[tokio::test]
async fn a_prompt_the_estimate_overcounts_keeps_the_output_it_asked_for() {
    let long = "word ".repeat(8_000);
    // The server counts 2,000 tokens, so 2,000 more still fit.
    let sent = measured(Some(2_000), &long, Some(2_000)).await.unwrap();
    assert_eq!(sent.ceiling, Some(2_000));
    assert!(sent.size.counted_exactly);
}

#[tokio::test]
async fn an_answer_the_window_cannot_hold_is_cut_to_the_room_the_count_leaves() {
    let long = "word ".repeat(8_000);
    // The server counts 6,500 tokens and the framing 24 more: the answer gets
    // the 1,668 left, not the 2,000 asked.
    let sent = measured(Some(6_500), &long, Some(2_000)).await.unwrap();
    assert_eq!(sent.ceiling, Some(1_668));
    // Only a prompt that fills the window is refused.
    for (tokens, counted) in [(Some(8_200), "(counted exactly)"), (None, "(estimated)")] {
        let refused = measured(tokens, &long, Some(2_000)).await.unwrap_err();
        assert!(
            matches!(
                refused,
                AppError::PromptExceedsWindow { window: 8_192, counted_exactly, .. }
                    if counted_exactly == tokens.is_some()
            ),
            "{refused}"
        );
        let told = refused.to_string();
        for expected in [
            counted,
            "leaves no room for an answer",
            "configured context window is 8192",
        ] {
            assert!(told.contains(expected), "{told}");
        }
    }
}

#[tokio::test]
async fn a_server_that_cannot_count_is_not_refused_on_the_estimates_margin() {
    // About 6,000 tokens at four characters a token: the margin reads 9,000,
    // past the 8,192 window; the plain estimate leaves room.
    let prose = "word ".repeat(4_800);
    let sent = measured(None, &prose, Some(2_000)).await.unwrap();
    assert_eq!(sent.ceiling, Some(2_000));
    assert!(!sent.size.counted_exactly);
    let sent = measured(None, &prose, None).await.unwrap();
    assert_eq!(sent.size.prompt_tokens + sent.room as usize, 8_192);
}

#[tokio::test]
async fn an_open_answer_is_given_the_room_the_prompt_leaves_and_never_more() {
    let long = "word ".repeat(8_000);
    // The estimate leaves nothing; the exact count leaves 2,168 of the 8,192.
    let sent = measured(Some(6_000), &long, None).await.unwrap();
    assert_eq!(sent.size.prompt_tokens + sent.room as usize, 8_192);
    assert!(sent.size.counted_exactly);
    // A prompt that fills the window leaves no room, and is refused.
    let refused = measured(Some(8_192), &long, None).await.unwrap_err();
    assert!(
        refused.to_string().contains("leaves no room for an answer"),
        "{refused}"
    );
}

/// A prompt not worth counting is recorded at its estimate plus the
/// template's framing (8 for the message, 16 for the answer), with or without
/// a tokenizer behind the port.
#[tokio::test]
async fn a_prompt_not_worth_counting_is_recorded_at_its_estimate_and_framing() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "tokens": [1] })),
        )
        .expect(0)
        .mount(&server)
        .await;
    let without = GatedModel::new();
    without.gate.add_permits(1);
    let with = GatedModel::new();
    with.gate.add_permits(1);
    let llms = [
        (scheduled(without.clone()), without),
        (
            scheduled(with.clone())
                .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri())),
            with,
        ),
    ];
    for (llm, model) in &llms {
        // "user" and "hello!!!" are 12 characters: 3 tokens.
        let mut capped = request("hello!!!", None);
        *legacy::says(&mut capped).max_output_tokens = Some(512);
        llm.complete(&capped).await.unwrap();
        let sent = model.seen.lock()[0].clone();
        assert_eq!(sent.size.prompt_tokens, 3 + 8 + 16);
        assert!(!sent.size.counted_exactly);
    }
}

/// Admission reserves the prompt the server counted, not the larger estimate
/// the count replaced.
#[tokio::test]
async fn a_counted_prompt_reserves_its_counted_size() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "tokens": vec![1; 2_000] })),
        )
        .mount(&server)
        .await;
    let model = GatedModel::new();
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::llama_server(2, 8_192),
    ));
    let llm = Arc::new(
        ScheduledLlm::new(model.clone(), scheduler)
            .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri())),
    );
    // About 10 000 tokens by the estimate each; the server counts 2 000.
    let calls: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|key| {
            let llm = Arc::clone(&llm);
            tokio::spawn(async move {
                let mut capped = request(&"x".repeat(40_000), None);
                *legacy::says(&mut capped).max_output_tokens = Some(512);
                capped.cache_key = Some(key.into());
                llm.complete(&capped).await
            })
        })
        .collect();
    let both_started = tokio::time::timeout(Duration::from_secs(1), async {
        while model.started.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    model.gate.add_permits(2);
    for call in calls {
        call.await.unwrap().unwrap();
    }
    assert!(
        both_started,
        "both calls fit the window by their counted size and run together"
    );
}

fn ranked(priority: InferencePriority, scope: &Arc<RankScope>) -> AdmissionRequest {
    AdmissionRequest {
        rank: Some(RankTicket::new(scope)),
        ..ask(priority, 1)
    }
}

/// A rank this scheduler has seen, whose scope stays alive: the scheduler
/// learns a rank from its first request.
async fn seen(scheduler: &Arc<InferenceScheduler>, rank: i64) -> Arc<RankScope> {
    let scope = RankScope::new(rank);
    let permit = scheduler
        .admit(ranked(InferencePriority::Background, &scope), None)
        .await
        .unwrap();
    drop(permit);
    scope
}

fn admit_in_background(
    scheduler: &Arc<InferenceScheduler>,
    request: AdmissionRequest,
) -> tokio::task::JoinHandle<Result<Permit>> {
    let scheduler = Arc::clone(scheduler);
    tokio::spawn(async move { scheduler.admit(request, None).await })
}

async fn admitted(handle: tokio::task::JoinHandle<Result<Permit>>) -> Permit {
    tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("the request was not admitted")
        .unwrap()
        .unwrap()
}

/// Like `admission_order`, but a request with a rank holds a scope of that
/// rank from the moment it queues until it has run.
async fn ranked_order(
    scheduler: &Arc<InferenceScheduler>,
    requests: Vec<(&'static str, InferencePriority, Option<i64>)>,
) -> Vec<&'static str> {
    let blocker = scheduler
        .admit(ask(InferencePriority::Interactive, 1), None)
        .await
        .unwrap();
    let order = Arc::new(SyncMutex::new(Vec::new()));
    let mut waiters = Vec::new();
    for (name, priority, rank) in requests {
        let scheduler = Arc::clone(scheduler);
        let order = Arc::clone(&order);
        waiters.push(tokio::spawn(async move {
            let scope = rank.map(RankScope::new);
            let request = AdmissionRequest {
                rank: scope.as_ref().map(RankTicket::new),
                ..ask(priority, 1)
            };
            let permit = scheduler.admit(request, None).await.unwrap();
            order.lock().push(name);
            drop(permit);
            drop(scope);
        }));
        settle().await;
    }
    drop(blocker);
    for waiter in waiters {
        tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("a request was never admitted")
            .unwrap();
    }
    let order = order.lock().clone();
    order
}

#[tokio::test]
async fn interactive_then_unranked_then_ranked_by_rank() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let order = ranked_order(
        &scheduler,
        vec![
            ("rank-2", InferencePriority::Verification, Some(2)),
            ("summary", InferencePriority::Background, None),
            ("rank-1", InferencePriority::Background, Some(1)),
            ("chat", InferencePriority::Interactive, None),
            ("judge", InferencePriority::Verification, None),
        ],
    )
    .await;
    assert_eq!(order, ["chat", "judge", "summary", "rank-1", "rank-2"]);
}

#[tokio::test]
async fn rank_comes_before_class_in_the_backlog() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let order = ranked_order(
        &scheduler,
        vec![
            ("rank-3-judge-1", InferencePriority::Verification, Some(3)),
            ("rank-3-judge-2", InferencePriority::Verification, Some(3)),
            ("rank-1-writer", InferencePriority::Background, Some(1)),
            ("rank-1-summary", InferencePriority::Maintenance, Some(1)),
        ],
    )
    .await;
    assert_eq!(
        order,
        [
            "rank-1-summary",
            "rank-1-writer",
            "rank-3-judge-1",
            "rank-3-judge-2"
        ]
    );
}

#[tokio::test]
async fn an_interactive_request_with_a_rank_is_still_interactive() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let order = ranked_order(
        &scheduler,
        vec![
            ("summary", InferencePriority::Background, None),
            ("rank-0-chat", InferencePriority::Interactive, Some(0)),
        ],
    )
    .await;
    assert_eq!(order, ["rank-0-chat", "summary"]);
}

#[tokio::test]
async fn a_single_slot_waits_for_the_head_rank_and_runs_the_moment_it_ends() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let head = seen(&scheduler, 1).await;
    let later = RankScope::new(2);
    let waiting = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
    settle().await;
    assert!(
        !waiting.is_finished(),
        "rank 2 must wait while rank 1 is alive, though the slot is free"
    );
    assert_eq!(scheduler.queued(), 1);

    // Nothing else happens: no request, no release.
    drop(head);
    let _permit = admitted(waiting).await;
}

#[tokio::test]
async fn the_head_rank_and_unranked_work_take_a_single_slot() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let head = seen(&scheduler, 1).await;
    let first = scheduler
        .admit(ranked(InferencePriority::Background, &head), None)
        .await
        .unwrap();
    drop(first);
    let second = scheduler
        .admit(ask(InferencePriority::Background, 1), None)
        .await
        .unwrap();
    drop(second);
}

#[tokio::test]
async fn eight_slots_keep_one_for_interactive_work_and_one_for_the_head() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(8),
    ));
    let head = seen(&scheduler, 1).await;
    let later = RankScope::new(2);
    let mut shared = Vec::new();
    for _ in 0..6 {
        let handle = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
        shared.push(admitted(handle).await);
    }
    let seventh = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
    settle().await;
    assert!(
        !seventh.is_finished(),
        "two slots are kept: one interactive, one for the head"
    );

    let head_call = admit_in_background(&scheduler, ranked(InferencePriority::Background, &head));
    let _head_call = admitted(head_call).await;
    let turn = admit_in_background(&scheduler, ask(InferencePriority::Interactive, 1));
    let _turn = admitted(turn).await;
    settle().await;
    assert!(!seventh.is_finished());
    assert_eq!(scheduler.queued(), 1);
}

#[tokio::test]
async fn a_head_already_running_is_the_slot_kept_for_it() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(8),
    ));
    let head = RankScope::new(1);
    let _running = scheduler
        .admit(ranked(InferencePriority::Background, &head), None)
        .await
        .unwrap();
    let later = RankScope::new(2);
    let mut shared = Vec::new();
    for _ in 0..6 {
        let handle = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
        shared.push(admitted(handle).await);
    }
    let seventh = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
    settle().await;
    assert!(
        !seventh.is_finished(),
        "one head, one interactive, six shared"
    );
}

#[tokio::test]
async fn unranked_work_may_use_the_slot_kept_for_the_head() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(8),
    ));
    let _head = seen(&scheduler, 1).await;
    let later = RankScope::new(2);
    let mut shared = Vec::new();
    for _ in 0..6 {
        let handle = admit_in_background(&scheduler, ranked(InferencePriority::Background, &later));
        shared.push(admitted(handle).await);
    }
    let unranked = admit_in_background(&scheduler, ask(InferencePriority::Background, 1));
    let _permit = admitted(unranked).await;
}

#[tokio::test]
async fn a_dead_scope_stops_reserving_and_the_next_rank_becomes_the_head() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let first = seen(&scheduler, 1).await;
    let second = RankScope::new(2);
    let third = RankScope::new(3);
    let second_call =
        admit_in_background(&scheduler, ranked(InferencePriority::Background, &second));
    let third_call = admit_in_background(&scheduler, ranked(InferencePriority::Background, &third));
    settle().await;
    assert!(!second_call.is_finished() && !third_call.is_finished());

    drop(first);
    drop(admitted(second_call).await);
    settle().await;
    assert!(!third_call.is_finished(), "rank 2 is the head now");

    drop(second);
    let _permit = admitted(third_call).await;
}

#[tokio::test]
async fn a_rank_that_ended_before_the_request_arrived_reserves_nothing() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    drop(seen(&scheduler, 1).await);
    let later = RankScope::new(2);
    let permit = scheduler
        .admit(ranked(InferencePriority::Background, &later), None)
        .await
        .unwrap();
    drop(permit);
}

#[tokio::test]
async fn a_cancelled_waiting_ranked_request_leaves_with_an_error() {
    let scheduler = Arc::new(InferenceScheduler::new(
        "test",
        BackendCapacity::concurrent(1),
    ));
    let _head = seen(&scheduler, 1).await;
    let later = RankScope::new(2);
    let cancel = CancellationToken::new();
    let waiting = {
        let scheduler = Arc::clone(&scheduler);
        let cancel = cancel.clone();
        let request = ranked(InferencePriority::Background, &later);
        tokio::spawn(async move { scheduler.admit(request, Some(&cancel)).await.map(|_| ()) })
    };
    settle().await;
    assert_eq!(scheduler.queued(), 1);
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result.unwrap_err().to_string(),
        cancelled_error().to_string()
    );
    assert_eq!(scheduler.queued(), 0);
}

#[tokio::test]
async fn unsupported_tokenize_endpoint_probes_once_and_falls_back_to_estimates() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;

    let model = GatedModel::new();
    model.gate.add_permits(4);
    let llm = scheduled(model.clone())
        .with_tokenizer(ServerTokenizer::new(reqwest::Client::new(), &server.uri()));
    assert!(llm.counts_tokens_exactly());

    // First exact count triggers one 404, marks /tokenize unsupported, and returns an estimate.
    let estimated = llm.count_tokens_exact("hello world").await.unwrap();
    assert_eq!(estimated, llm.count_tokens("hello world"));
    assert!(!llm.counts_tokens_exactly());

    // Subsequent count_tokens_exact and large complete() calls never hit /tokenize again
    // and keep counted_exactly = false on fitting.
    let _ = llm.count_tokens_exact("another probe").await.unwrap();
    let long = "word ".repeat(4_800);
    let mut capped = request(&long, None);
    *legacy::says(&mut capped).max_output_tokens = Some(1_000);
    llm.complete(&capped).await.unwrap();
    llm.complete(&capped).await.unwrap();

    let seen = model.seen.lock();
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].size.counted_exactly);
    assert!(!seen[1].size.counted_exactly);
}
