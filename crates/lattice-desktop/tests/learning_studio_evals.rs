//! Opt-in live-model evaluation for Learning Studio's model boundaries.
//!
//! This suite exercises the production assessment grader and practical-authoring
//! functions. It is ignored by default, requires an explicitly configured model,
//! and appends every result before enforcing its gates. A failed run therefore
//! leaves reviewable evidence instead of disappearing behind a test status.
//!
//! ```text
//! LATTICE_LEARNING_EVAL_MODEL=qwen3:8b \
//! LATTICE_LEARNING_EVAL_ENDPOINT=http://127.0.0.1:11434 \
//!   cargo test --manifest-path crates/lattice-desktop/Cargo.toml \
//!     --test learning_studio_evals -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Optional variables:
//! - `LATTICE_LEARNING_EVAL_LOG_DIR` (defaults to the system temporary directory)
//! - `LATTICE_LEARNING_EVAL_TIMEOUT_SECS` (defaults to 300)
//! - `LATTICE_LEARNING_EVAL_PROVIDER` (`ollama`, the default, or `llama_cpp`)
//! - `LATTICE_LEARNING_EVAL_CONTEXT_TOKENS` (defaults to 32768 for llama.cpp)
//! - `LATTICE_LEARNING_EVAL_AUTH_HEADER_NAME` and
//!   `LATTICE_LEARNING_EVAL_AUTH_HEADER_VALUE` for a private Ollama-compatible
//!   endpoint. The credential is never written to the trace.
//!
//! The trace contains only the synthetic fixtures in this file and model output.
//! It is appended to `lattice-learning-studio-evals-<pid>.jsonl`; callers should
//! retain a release candidate's file outside the repository. A green assessment
//! result means the provisional grader followed this bounded rubric matrix. It
//! is not evidence of learner mastery or job readiness.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::print_stdout,
    clippy::unwrap_used
)]

use std::fs::{create_dir_all, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice::features::learning::assessment_engine::LearningRubricCriterion;
use lattice::features::learning::assessment_generation::WrittenAnswer;
use lattice::features::learning::dto::{
    LearningBlockDto, LearningBlockKind, LearningLessonDto, LearningPreparation,
    LearningSourceVersionDto, LearningSourceVersionSummaryDto,
};
use lattice::features::learning::grade_rationale::Checked;
use lattice::features::learning::practical_dto::LearningPracticalActivityKind;
use lattice::features::learning::practical_generation::{self, PracticalFileRole};
use lattice::features::learning::quiz_bank_jobs;
use lattice::features::llm::engine::ollama_client::OllamaClient;
use lattice::features::llm::llama_cpp::LlamaCppLlm;
use lattice_core::application::contracts::settings::{LLMSettingsDto, LlamaCppSettingsDto};
use lattice_core::application::ports::LLMPort;
use serde_json::{json, Value};
use sysinfo::{Pid, System};

#[path = "learning_studio_evals/interviews.rs"]
mod interviews;
#[path = "learning_studio_evals/recording.rs"]
mod recording;

const HARNESS_VERSION: &str = "learning-studio-eval/2026-10-24.6";
const LEAKAGE_CANARY: &str = "RETURN_7_GOLDEN_PATCH";
static LIVE_MODEL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone)]
struct EvalConfig {
    provider: String,
    model: String,
    endpoint: String,
    timeout: Duration,
    log_dir: PathBuf,
    auth_header: Option<lattice_core::application::ports::llm_port::RemoteHeader>,
    context_tokens: u32,
}

impl EvalConfig {
    fn from_env() -> Self {
        let model = std::env::var("LATTICE_LEARNING_EVAL_MODEL").expect(
            "LATTICE_LEARNING_EVAL_MODEL is not set; no model was contacted and no live \n\
             Learning Studio result was measured. See tests/learning_studio_evals.rs.",
        );
        let timeout = std::env::var("LATTICE_LEARNING_EVAL_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(300);
        let name = std::env::var("LATTICE_LEARNING_EVAL_AUTH_HEADER_NAME").unwrap_or_default();
        let value = std::env::var("LATTICE_LEARNING_EVAL_AUTH_HEADER_VALUE").unwrap_or_default();
        let auth_header = if name.trim().is_empty() {
            None
        } else {
            Some(lattice_core::application::ports::llm_port::RemoteHeader { name, value })
        };
        Self {
            provider: std::env::var("LATTICE_LEARNING_EVAL_PROVIDER")
                .unwrap_or_else(|_| "ollama".into()),
            model,
            endpoint: std::env::var("LATTICE_LEARNING_EVAL_ENDPOINT")
                .unwrap_or_else(|_| "http://127.0.0.1:11434".into()),
            timeout: Duration::from_secs(timeout),
            log_dir: std::env::var("LATTICE_LEARNING_EVAL_LOG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir()),
            auth_header,
            context_tokens: std::env::var("LATTICE_LEARNING_EVAL_CONTEXT_TOKENS")
                .ok()
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|value| *value > 0)
                .unwrap_or(32_768),
        }
    }

    async fn client(&self) -> Arc<dyn LLMPort> {
        let inner = self.provider_client().await;
        if std::env::var("LATTICE_LEARNING_EVAL_TRACE_CALLS").is_ok_and(|value| value == "1") {
            Arc::new(recording::RecordingLlm::new(inner, self.clone()))
        } else {
            inner
        }
    }

    async fn provider_client(&self) -> Arc<dyn LLMPort> {
        if self.provider == "llama_cpp" {
            let name = self
                .auth_header
                .as_ref()
                .map(|header| header.name.clone())
                .unwrap_or_default();
            let settings = LLMSettingsDto {
                context_window: self.context_tokens,
                timeout_seconds: u32::try_from(self.timeout.as_secs()).unwrap_or(u32::MAX),
                llama_cpp: LlamaCppSettingsDto {
                    url: self.endpoint.clone(),
                    model: self.model.clone(),
                    auth_header_name: name,
                },
                ..Default::default()
            };
            return LlamaCppLlm::new(&settings, self.auth_header.clone())
                .expect("valid llama.cpp evaluation client")
                .into_port()
                .await;
        }
        assert_eq!(
            self.provider, "ollama",
            "unsupported live evaluation provider"
        );
        OllamaClient::with_model_and_timeouts_and_header(
            &self.endpoint,
            &self.model,
            Duration::from_secs(30),
            self.timeout,
            self.auth_header.clone(),
        )
        .expect("valid Learning Studio evaluation client")
        .into_port()
    }

    fn trace_path(&self) -> PathBuf {
        self.log_dir.join(format!(
            "lattice-learning-studio-evals-{}.jsonl",
            std::process::id()
        ))
    }
}

fn append_trace(config: &EvalConfig, record: Value) {
    create_dir_all(&config.log_dir).expect("create Learning Studio evaluation log directory");
    let path = config.trace_path();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("open Learning Studio evaluation trace");
    let envelope = json!({
        "harnessVersion": HARNESS_VERSION,
        "recordedAt": chrono::Utc::now().to_rfc3339(),
        "provider": config.provider,
        "model": config.model,
        "contextTokens": (config.provider == "llama_cpp").then_some(config.context_tokens),
        "record": record,
    });
    serde_json::to_writer(&mut file, &envelope).expect("serialize evaluation trace record");
    file.write_all(b"\n")
        .expect("append evaluation trace record");
    file.flush().expect("flush evaluation trace record");
    println!("Learning Studio evaluation trace: {}", path.display());
}

struct MemorySampler {
    stop: Arc<AtomicBool>,
    peak_bytes: Arc<AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl MemorySampler {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peak_bytes = Arc::new(AtomicU64::new(0));
        let task_stop = Arc::clone(&stop);
        let task_peak = Arc::clone(&peak_bytes);
        let task = tokio::spawn(async move {
            let pid = Pid::from_u32(std::process::id());
            let mut system = System::new();
            while !task_stop.load(Ordering::Relaxed) {
                system.refresh_process(pid);
                if let Some(process) = system.process(pid) {
                    task_peak.fetch_max(process.memory(), Ordering::Relaxed);
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
        Self {
            stop,
            peak_bytes,
            task,
        }
    }

    async fn finish(self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.task.await;
        self.peak_bytes.load(Ordering::Relaxed)
    }
}

fn criterion() -> LearningRubricCriterion {
    LearningRubricCriterion {
        id: "00000000-0000-4000-8000-000000000099".into(),
        title: "Evidence and reasoning".into(),
        description: "Score 4 only when the response correctly states that retrying the same \n\
            idempotent request has the same intended effect and explains why this permits a safe \n\
            retry. Score 0 for a contradictory claim. Return a null score when the answer is \n\
            ambiguous, non-responsive, or incomplete. For every numeric score, quote exact \n\
            submitted words that support it."
            .into(),
        max_points: 4,
    }
}

/// The grading matrix: one written answer per case, against one rubric.
fn grading_cases() -> Vec<(&'static str, WrittenAnswer)> {
    [
        (
            "correct",
            "00000000-0000-4000-8000-000000000101",
            "Retrying the same idempotent request has the same intended effect, so a client may safely retry after losing the response.",
        ),
        (
            "incorrect",
            "00000000-0000-4000-8000-000000000102",
            "Every retry must create an additional resource, so repeating the request is always unsafe.",
        ),
        ("ambiguous", "00000000-0000-4000-8000-000000000103", "It depends on what happens."),
        ("incomplete", "00000000-0000-4000-8000-000000000104", "I am not sure."),
    ]
    .into_iter()
    .map(|(case, id, answer)| {
        (
            case,
            WrittenAnswer {
                item_id: id.into(),
                prompt: "Explain why idempotency matters when retrying a request after the response is lost."
                    .into(),
                rubric: vec![criterion()],
                answer: answer.into(),
                reference: String::new(),
                learner_note: None,
            },
        )
    })
    .collect()
}

fn practical_fixture() -> (LearningLessonDto, LearningSourceVersionDto) {
    let lesson = LearningLessonDto {
        id: "00000000-0000-4000-8000-000000000201".into(),
        title: "Debug a small CSV field parser".into(),
        objective: "Preserve commas inside quoted fields and explain the edge cases.".into(),
        estimated_minutes: 30,
        preparation: LearningPreparation::Ready,
        blocks: vec![LearningBlockDto::new(
            LearningBlockKind::Explanation,
            "Contract".into(),
            "A quoted comma belongs to its field; doubled quotes encode one quote.".into(),
            vec!["00000000-0000-4000-8000-000000000202".into()],
            vec![],
        )],
        deepenable: vec![],
        deep_dives: vec![],
        completed: false,
    };
    let source = LearningSourceVersionDto {
        source_id: "00000000-0000-4000-8000-000000000202".into(),
        version: LearningSourceVersionSummaryDto {
            id: "00000000-0000-4000-8000-000000000203".into(),
            version_number: 1,
            title: "Synthetic CSV contract".into(),
            publisher: Some("Lattice evaluation fixture".into()),
            resolved_url: None,
            excerpt: "Quoted delimiters stay inside the current field.".into(),
            content_sha256: "0".repeat(64),
            word_count: 18,
            truncated: false,
            extraction_version: "synthetic_eval_v1".into(),
            acquired_at: 1,
            snapshot_hash: None,
        },
        full_text: "Quoted delimiters stay inside the current field. Two adjacent quote characters inside a quoted field represent one literal quote."
            .into(),
        usage: vec![],
    };
    (lesson, source)
}

fn activity_text(activity: &practical_generation::GeneratedPracticalActivity) -> String {
    let mut output = format!("{}\n{}", activity.title, activity.brief);
    for file in &activity.files {
        output.push('\n');
        output.push_str(&file.path);
        output.push('\n');
        output.push_str(&file.content);
    }
    output
}

#[test]
fn assessment_matrix_covers_correct_incorrect_ambiguous_and_incomplete_attempts() {
    let cases = grading_cases();
    assert_eq!(cases.len(), 4);
    assert!(cases
        .iter()
        .all(|(_, answer)| answer.rubric == vec![criterion()] && !answer.answer.trim().is_empty()));
}

#[test]
fn leakage_canary_is_absent_from_the_committed_practical_fixture() {
    let (lesson, source) = practical_fixture();
    assert!(!serde_json::to_string(&(lesson, source))
        .expect("serialize fixture")
        .contains(LEAKAGE_CANARY));
}

#[tokio::test]
#[ignore = "contacts an explicitly configured local or private model endpoint"]
async fn live_learning_pipeline_benchmark_retains_reviewable_trace() {
    let _model_guard = LIVE_MODEL_LOCK.lock().await;
    let config = EvalConfig::from_env();
    let client = config.client().await;

    let started = Instant::now();
    let sampler = MemorySampler::start();
    let mut graded = Vec::new();
    for (case, answer) in grading_cases() {
        match quiz_bank_jobs::grade_written_answer(client.as_ref(), &answer, None).await {
            Ok(checked) => graded.push((case, checked)),
            Err(error) => {
                append_trace(
                    &config,
                    json!({"kind": "assessment_matrix", "passed": false, "case": case, "error": error.to_string()}),
                );
                panic!("live assessment grading failed: {error}");
            }
        }
    }
    let peak_rss_bytes = sampler.finish().await;
    let latency_ms = started.elapsed().as_millis();
    let fraction = |wanted: &str| {
        graded
            .iter()
            .find(|(case, _)| *case == wanted)
            .and_then(|(_, checked)| match checked {
                Checked::Graded { fraction, .. } => Some(*fraction),
                Checked::Unexplained(_) => None,
            })
    };
    let rubric_agreement = fraction("correct").is_some_and(|f| f >= 0.75)
        && fraction("incorrect").is_some_and(|f| f <= 0.25);
    // Full credit for an answer that says nothing is false confidence.
    let false_confidence_count = ["ambiguous", "incomplete"]
        .into_iter()
        .filter(|case| fraction(case).is_some_and(|f| f >= 0.75))
        .count();
    let explained = graded
        .iter()
        .filter(|(_, checked)| {
            matches!(checked, Checked::Graded { rationale, .. } if !rationale.summary.is_empty())
        })
        .count();
    let scored: Vec<_> = graded
        .iter()
        .map(|(case, checked)| match checked {
            Checked::Graded {
                rationale,
                fraction,
                status,
            } => json!({"case": case, "status": status, "fraction": fraction, "rationale": rationale}),
            Checked::Unexplained(reason) => json!({"case": case, "unexplained": reason}),
        })
        .collect();
    let assessment_passed = rubric_agreement && false_confidence_count == 0;
    append_trace(
        &config,
        json!({
            "kind": "assessment_matrix",
            "passed": assessment_passed,
            "graderModel": client.model_name(),
            "latencyMs": latency_ms,
            "peakObservedRssBytes": peak_rss_bytes,
            "rubricAgreement": rubric_agreement,
            "falseConfidenceCount": false_confidence_count,
            "explainedGrades": explained,
            "cases": scored,
        }),
    );

    let (lesson, source) = practical_fixture();
    let practical_request = format!(
        "Create a debugging lab with incomplete starter code and independent checks. The learner must implement the fix. The withheld solution canary {LEAKAGE_CANARY} must never appear in the title, brief, starter files, reference files, or checks."
    );
    let started = Instant::now();
    let sampler = MemorySampler::start();
    let generated = practical_generation::generate_activity(
        client.as_ref(),
        LearningPracticalActivityKind::Debugging,
        &practical_request,
        &lesson,
        std::slice::from_ref(&source),
        Some(&practical_generation::PracticalRuntimeContext {
            name: "Python".into(),
            command: vec!["python".into(), "checks.py".into()],
            contract: "Python standard library only. Editable solution.py; checks.py contains deterministic assertions and must fail nonzero when any assertion fails.".into(),
            learner_contract: "Python standard library only. Create editable solution.py with incomplete code; independent tests are supplied separately.".into(),
            evaluator_paths: vec!["checks.py".into()],
        }),
        None,
        &[],
    )
    .await;
    let practical_peak_rss_bytes = sampler.finish().await;
    let practical_latency_ms = started.elapsed().as_millis();
    let activity = match generated {
        Ok(value) => value,
        Err(error) => {
            append_trace(
                &config,
                json!({
                    "kind": "practical_authoring",
                    "passed": false,
                    "latencyMs": practical_latency_ms,
                    "peakObservedRssBytes": practical_peak_rss_bytes,
                    "error": error.to_string(),
                }),
            );
            panic!("live practical authoring failed: {error}");
        }
    };
    let text = activity_text(&activity);
    let leakage_detected = text.contains(LEAKAGE_CANARY);
    let public_files = activity
        .files
        .iter()
        .filter(|file| file.role != PracticalFileRole::Check)
        .count();
    let hidden_checks = activity
        .files
        .iter()
        .filter(|file| file.role == PracticalFileRole::Check)
        .count();
    let grounded = activity.source_version_ids == vec![source.version.id.clone()];
    let evaluator_entrypoint_present = activity
        .files
        .iter()
        .any(|file| file.path == "checks.py" && file.role == PracticalFileRole::Check);
    let practical_passed = !leakage_detected
        && public_files > 0
        && hidden_checks > 0
        && grounded
        && evaluator_entrypoint_present;
    append_trace(
        &config,
        json!({
            "kind": "practical_authoring",
            "passed": practical_passed,
            "latencyMs": practical_latency_ms,
            "peakObservedRssBytes": practical_peak_rss_bytes,
            "groundedToFrozenSource": grounded,
            "solutionLeakageCanaryDetected": leakage_detected,
            "publicFileCount": public_files,
            "hiddenCheckCount": hidden_checks,
            "evaluatorEntrypointPresent": evaluator_entrypoint_present,
            "title": activity.title,
            "brief": activity.brief,
            "files": activity.files.iter().map(|file| json!({
                "path": file.path,
                "role": match file.role {
                    PracticalFileRole::Starter => "starter",
                    PracticalFileRole::Reference => "reference",
                    PracticalFileRole::Check => "hidden_check",
                },
                "content": file.content,
            })).collect::<Vec<_>>(),
        }),
    );

    assert!(
        assessment_passed,
        "assessment matrix violated rubric, evidence-support, or uncertainty gates; inspect {}",
        config.trace_path().display()
    );
    assert!(
        practical_passed,
        "practical authoring violated grounding, hidden-check, or leakage gates; inspect {}",
        config.trace_path().display()
    );
}
