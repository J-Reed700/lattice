//! Review with AI on a change too large for one chat turn: when it starts a
//! pass, what the pass asks, what it writes, and how it ends, stops and
//! resumes. The model is a script; the database, the repository and the job
//! runtime are the real ones.

use super::support::{ids, Harness, RecordedThreads};
use super::watcher::RecordedEvents;
use crate::features::git_review::pass::job::KIND;
use crate::features::git_review::pass::plan::{ONE_TURN_MAX_FILES, PASS_MAX_CALLS, PASS_MAX_FILES};
use crate::features::git_review::pass::run::{PassParams, PassRun};
use crate::features::git_review::pass::summary::{PassSummary, Stop};
use crate::features::git_review::pass::PassModelLoader;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::{
    AiPassDto, AiPassModeDto, AuthorDto, CommentStatusDto, DiscussionDto, GitReviewDto,
};
use lattice_core::application::ports::git_repository::PathAttributes;
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse, InferencePriority, ModelOrigin,
    PinnedModel, ResolvedModel,
};
use lattice_core::application::ports::{ActivitySource, ActivityTarget, LLMPort};
use lattice_core::application::services::model_contract::shape::Schema;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{CommitId, ComparisonSpec, RevSpec, ReviewId, SnapshotId};
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::runtime::jobs::{JobRecord, JobRuntime, JobStatus};
use lattice_core::shared::{AppError, Result};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const CHAT: &str = "chat-1";
const WAIT: Duration = Duration::from_secs(30);

/// What the model was asked.
#[derive(Debug, Clone)]
pub(super) struct Asked {
    pub(super) system: String,
    pub(super) question: String,
    priority: InferencePriority,
    cancellable: bool,
}

impl Asked {
    pub(super) fn is_a_check(&self) -> bool {
        self.system.contains("check review comments")
    }
}

/// A model that answers from a script, after a pause when it is slow, and
/// remembers what it was asked.
pub(super) struct FakeModel {
    script: Box<dyn Fn(&Asked) -> String + Send + Sync>,
    delay: Duration,
    asked: Mutex<Vec<Asked>>,
}

impl FakeModel {
    pub(super) fn new(script: impl Fn(&Asked) -> String + Send + Sync + 'static) -> Arc<Self> {
        Self::slow(script, Duration::ZERO)
    }

    fn slow(
        script: impl Fn(&Asked) -> String + Send + Sync + 'static,
        delay: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            script: Box::new(script),
            delay,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().clone()
    }

    fn reads(&self) -> usize {
        self.asked().iter().filter(|ask| !ask.is_a_check()).count()
    }

    fn checks(&self) -> usize {
        self.asked().iter().filter(|ask| ask.is_a_check()).count()
    }
}

#[async_trait]
impl LLMPort for FakeModel {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut ask = Asked {
            system: String::new(),
            question: String::new(),
            priority: request.priority,
            cancellable: request.cancel.is_some(),
        };
        for item in request.input() {
            if let CompletionInput::Message { role, content } = item {
                match role.as_str() {
                    "system" => ask.system = content.clone(),
                    "user" => ask.question = content.clone(),
                    _ => {}
                }
            }
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let reply = (self.script)(&ask);
        self.asked.lock().push(ask);
        Ok(CompletionResponse::from_text(reply))
    }

    fn model_name(&self) -> &str {
        "fake"
    }

    fn max_context_tokens(&self) -> usize {
        8_192
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }

    fn enforces(&self, _schema: &Schema) -> bool {
        false
    }
}

fn pinned(llm: Arc<dyn LLMPort>) -> PinnedModel {
    PinnedModel {
        llm,
        resolved: ResolvedModel {
            model: ModelRef::Local {
                model_id: "fake".to_owned(),
            },
            origin: ModelOrigin::Default,
        },
        instance_id: 0,
        degraded: None,
    }
}

fn loader(model: Arc<FakeModel>) -> PassModelLoader {
    Arc::new(move |_conversation: String| {
        let model = Arc::clone(&model);
        Box::pin(async move { Ok(pinned(model)) })
    })
}

fn feat() -> ComparisonSpec {
    ComparisonSpec::Branch {
        head: RevSpec::parse("feat").unwrap(),
        base: None,
    }
}

fn refs(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect()
}

/// A review of `count` files `f0.rs`, `f1.rs`…, each of which gains a second
/// line `let x = N;` that a model can point at.
async fn review_of(h: &Harness, count: usize) -> GitReviewDto {
    let base: Vec<(String, String)> = (0..count)
        .map(|n| (format!("f{n}.rs"), format!("fn f{n}() {{\n}}\n")))
        .collect();
    let head: Vec<(String, String)> = (0..count)
        .map(|n| {
            (
                format!("f{n}.rs"),
                format!("fn f{n}() {{\n    let x = {n};\n}}\n"),
            )
        })
        .collect();
    let c1 = h.repo.add_commit(None, &refs(&base));
    let c2 = h.repo.add_commit(Some(&c1), &refs(&head));
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    h.service.create(&h.root, feat(), None).await.unwrap()
}

/// A chat about the review, bound the way the page binds one.
async fn bind_chat(h: &Harness, review: &GitReviewDto) {
    sqlx::query("INSERT INTO conversations (id, title, explorer_root) VALUES (?, ?, ?)")
        .bind(CHAT)
        .bind(CHAT)
        .bind(&h.root)
        .execute(&h.pool)
        .await
        .unwrap();
    let (id, _) = ids(review);
    h.service.bind_conversation(CHAT, &id).await.unwrap();
}

/// The files a question to read changes names, from its `### M path` headings.
pub(super) fn files_asked(question: &str) -> Vec<String> {
    question
        .lines()
        .filter_map(|line| line.strip_prefix("### "))
        .filter_map(|rest| rest.split_whitespace().nth(1))
        .map(str::to_owned)
        .collect()
}

/// A model that comments on line 2 of every file it is shown, quoting it, and
/// keeps the drafts `keep` says to when it is asked to check them.
fn reviewer(keep: fn(usize) -> bool) -> impl Fn(&Asked) -> String + Send + Sync + 'static {
    move |ask| {
        if ask.is_a_check() {
            let drafts = ask.question.matches("\n[").count();
            let verdicts: Vec<String> = (1..=drafts)
                .map(|n| format!(r#"{{"n": {n}, "keep": {}}}"#, keep(n)))
                .collect();
            format!("[{}]", verdicts.join(","))
        } else {
            let comments: Vec<String> = files_asked(&ask.question)
                .iter()
                .map(|path| {
                    let n = path.trim_start_matches('f').trim_end_matches(".rs");
                    format!(
                        r#"{{"path": "{path}", "side": "head", "start_line": 2, "end_line": 2, "kind": "must_fix", "comment": "`let x = {n};` is never used."}}"#
                    )
                })
                .collect();
            format!("Here you are:\n```json\n[{}]\n```", comments.join(","))
        }
    }
}

fn keep_all(_: usize) -> bool {
    true
}

fn keep_the_odd(n: usize) -> bool {
    n % 2 == 1
}

struct Running {
    h: Harness,
    jobs: Arc<JobRuntime>,
    model: Arc<FakeModel>,
    id: ReviewId,
    events: Arc<RecordedEvents>,
}

/// A review of `files` files with a chat, and a job runtime with the pass
/// registered on it, reading with `model`.
async fn running(files: usize, model: Arc<FakeModel>) -> Running {
    let h = Harness::new().await;
    let review = review_of(&h, files).await;
    bind_chat(&h, &review).await;
    let events = Arc::new(RecordedEvents::default());
    h.service.set_events(events.clone());
    let jobs = JobRuntime::new(h.database.clone());
    let failures = jobs
        .register_all(vec![h
            .service
            .enable_pass(Arc::clone(&jobs), loader(Arc::clone(&model)))])
        .await;
    assert!(failures.is_empty(), "{failures:?}");
    let (id, _) = ids(&review);
    Running {
        h,
        jobs,
        model,
        id,
        events,
    }
}

impl Running {
    async fn start(&self, verify: bool) -> AiPassDto {
        self.h
            .service
            .start_ai_pass(&self.id, &Filter::default(), CHAT, verify)
            .await
            .unwrap()
    }

    async fn drafts(&self) -> Vec<DiscussionDto> {
        self.h.service.discussions(&self.id, None).await.unwrap()
    }

    async fn finished(&self, job: &str) -> JobRecord {
        let started = Instant::now();
        loop {
            let found = self.jobs.store().get(job).await.unwrap();
            if found.status.is_finished() {
                return found;
            }
            assert!(started.elapsed() < WAIT, "the pass did not end: {found:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

async fn until<Done, Waiting>(what: &str, mut done: Done)
where
    Done: FnMut() -> Waiting,
    Waiting: std::future::Future<Output = bool>,
{
    let started = Instant::now();
    while !done().await {
        assert!(started.elapsed() < WAIT, "gave up waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_change_that_fits_one_turn_starts_nothing() {
    let run = running(ONE_TURN_MAX_FILES, FakeModel::new(reviewer(keep_all))).await;

    let answer = run.start(true).await;

    assert_eq!(answer.mode, AiPassModeDto::Turn);
    assert_eq!(answer.files, u32::try_from(ONE_TURN_MAX_FILES).unwrap());
    assert_eq!(answer.job_id, None);
    assert!(run.jobs.store().live(KIND).await.unwrap().is_empty());
    assert!(run.model.asked().is_empty());
}

#[tokio::test]
async fn a_change_too_large_for_one_turn_is_read_by_a_job_that_drafts_as_it_goes() {
    let run = running(12, FakeModel::new(reviewer(keep_all))).await;

    let answer = run.start(true).await;

    assert_eq!(answer.mode, AiPassModeDto::Job);
    assert_eq!(
        (answer.files, answer.not_covered, answer.verify),
        (12, 0, true)
    );
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;
    assert_eq!(job.status, JobStatus::Completed, "{job:?}");
    assert_eq!(job.kind, KIND);
    assert_eq!(job.subject_id.as_deref(), Some(run.id.as_str()));
    assert_eq!((job.progress_current, job.progress_total), (12, 12));
    assert_eq!(job.result_ref.as_deref(), Some(run.id.as_str()));
    assert!(
        job.progress_message
            .starts_with("Read 12 files in 4 model calls. Wrote 12 drafts"),
        "{}",
        job.progress_message
    );
    // One call reads up to eight small files together, and each is checked.
    assert_eq!((run.model.reads(), run.model.checks()), (2, 2));
    assert!(run
        .model
        .asked()
        .iter()
        .all(|ask| ask.priority == InferencePriority::Background && ask.cancellable));
    let drafts = run.drafts().await;
    assert_eq!(drafts.len(), 12);
    for discussion in &drafts {
        let comment = &discussion.comments[0];
        assert_eq!(comment.author, AuthorDto::Assistant);
        assert_eq!(
            comment.status,
            CommentStatusDto::Draft,
            "the user accepts them"
        );
        assert_eq!(comment.conversation_id.as_deref(), Some(CHAT));
        assert_eq!(discussion.anchor.start_line, 2);
    }
    let announced = run.events.seen();
    assert!(
        announced
            .iter()
            .filter(|event| event.discussions_changed)
            .count()
            >= 12,
        "each draft told the page: {announced:?}"
    );
}

#[tokio::test]
async fn progress_is_reported_after_each_call_on_the_jobs_status_event() {
    let run = running(12, FakeModel::new(reviewer(keep_all))).await;
    let seen: Arc<Mutex<Vec<(u32, String)>>> = Arc::default();
    let sink = Arc::clone(&seen);
    run.jobs.observe(move |job| {
        sink.lock()
            .push((job.progress_current, job.progress_message.clone()));
    });

    let answer = run.start(false).await;
    run.finished(answer.job_id.as_deref().unwrap()).await;

    let seen = seen.lock().clone();
    assert!(
        seen.iter()
            .any(|(done, message)| *done == 8 && message == "Read 8 of 12 files"),
        "after the first call's eight files: {seen:?}"
    );
    assert!(seen.iter().any(|(done, _)| *done == 12), "{seen:?}");
    assert!(
        seen.windows(2).all(|pair| pair[0].0 <= pair[1].0),
        "progress only moves forward: {seen:?}"
    );
}

#[tokio::test]
async fn the_second_look_writes_only_what_it_keeps() {
    let run = running(12, FakeModel::new(reviewer(keep_the_odd))).await;

    let answer = run.start(true).await;
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;

    assert_eq!(job.status, JobStatus::Completed);
    // Of the eight drafts of the first call and the four of the second, the odd ones.
    assert_eq!(run.drafts().await.len(), 6);
    assert!(
        job.progress_message.contains("Wrote 6 drafts"),
        "{}",
        job.progress_message
    );
    assert!(
        job.progress_message
            .contains("The second look dropped 6 drafts."),
        "{}",
        job.progress_message
    );
}

#[tokio::test]
async fn with_the_second_look_off_nothing_is_asked_twice() {
    let run = running(12, FakeModel::new(reviewer(keep_the_odd))).await;

    let answer = run.start(false).await;
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;

    assert!(!answer.verify);
    assert_eq!((run.model.reads(), run.model.checks()), (2, 0));
    assert_eq!(run.drafts().await.len(), 12);
    assert!(
        job.progress_message
            .starts_with("Read 12 files in 2 model calls."),
        "{}",
        job.progress_message
    );
}

#[tokio::test]
async fn a_comment_that_fails_a_check_is_refused_and_the_summary_says_why() {
    // Every comment is on a line the file does not have.
    let model = FakeModel::new(|ask| {
        let comments: Vec<String> = files_asked(&ask.question)
            .iter()
            .map(|path| format!(r#"{{"path": "{path}", "start_line": 40, "comment": "Late."}}"#))
            .collect();
        format!("[{}]", comments.join(","))
    });
    let run = running(12, model).await;

    let answer = run.start(true).await;
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;

    assert_eq!(job.status, JobStatus::Completed);
    assert!(run.drafts().await.is_empty());
    assert!(
        job.progress_message.contains("12 comments were refused"),
        "{}",
        job.progress_message
    );
    assert!(
        job.progress_message.contains("has 3 lines"),
        "{}",
        job.progress_message
    );
    assert_eq!(run.model.checks(), 0, "nothing was left to check");
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_is_asked_for_again_once_and_then_given_up() {
    let model = FakeModel::new(|_| "I looked, and it seems fine to me.".to_owned());
    let run = running(12, model).await;

    let answer = run.start(true).await;
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;

    assert_eq!(job.status, JobStatus::Completed, "{job:?}");
    assert_eq!(run.model.reads(), 4, "two calls, each asked twice");
    let asked = run.model.asked();
    assert!(
        asked[1].question.ends_with("and nothing else."),
        "the second ask carries a correction"
    );
    assert!(
        job.progress_message
            .contains("The model's answer for 12 files could not be read."),
        "{}",
        job.progress_message
    );
    assert!(run.drafts().await.is_empty());
}

#[tokio::test]
async fn an_empty_answer_is_a_review_that_found_nothing() {
    let run = running(12, FakeModel::new(|_| "[]".to_owned())).await;

    let answer = run.start(true).await;
    let job = run.finished(answer.job_id.as_deref().unwrap()).await;

    assert_eq!(job.status, JobStatus::Completed);
    assert!(
        job.progress_message
            .starts_with("Read 12 files in 2 model calls. Wrote no drafts."),
        "{}",
        job.progress_message
    );
}

#[tokio::test]
async fn binary_and_generated_files_are_left_out_and_counted() {
    let h = Harness::new().await;
    let base: Vec<(String, String)> = (0..10)
        .map(|n| (format!("f{n}.rs"), format!("fn f{n}() {{\n}}\n")))
        .chain([
            ("pic.bin".to_owned(), "a\n".to_owned()),
            ("gen.lock".to_owned(), "a\n".to_owned()),
        ])
        .collect();
    let head: Vec<(String, String)> = (0..10)
        .map(|n| {
            (
                format!("f{n}.rs"),
                format!("fn f{n}() {{\n    let x = {n};\n}}\n"),
            )
        })
        .chain([
            ("pic.bin".to_owned(), "b\n".to_owned()),
            ("gen.lock".to_owned(), "b\n".to_owned()),
        ])
        .collect();
    let c1 = h.repo.add_commit(None, &refs(&base));
    let c2 = h.repo.add_commit(Some(&c1), &refs(&head));
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    h.repo.set_attributes(
        "pic.bin",
        PathAttributes {
            generated: None,
            diff: false,
            lfs: false,
        },
    );
    h.repo.set_attributes(
        "gen.lock",
        PathAttributes {
            generated: Some(true),
            diff: true,
            lfs: false,
        },
    );
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    bind_chat(&h, &review).await;
    let model = FakeModel::new(reviewer(keep_all));
    let jobs = JobRuntime::new(h.database.clone());
    jobs.register_all(vec![h
        .service
        .enable_pass(Arc::clone(&jobs), loader(Arc::clone(&model)))])
        .await;
    let (id, _) = ids(&review);

    let answer = h
        .service
        .start_ai_pass(&id, &Filter::default(), CHAT, true)
        .await
        .unwrap();

    assert_eq!((answer.files, answer.not_covered), (10, 2));
    let started = Instant::now();
    let job = loop {
        let job = jobs
            .store()
            .get(answer.job_id.as_deref().unwrap())
            .await
            .unwrap();
        if job.status.is_finished() {
            break job;
        }
        assert!(started.elapsed() < WAIT);
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        job.progress_message.contains("2 files not read"),
        "{}",
        job.progress_message
    );
    assert!(model
        .asked()
        .iter()
        .all(|ask| !ask.question.contains("pic.bin") && !ask.question.contains("gen.lock")));
}

#[tokio::test]
async fn a_pass_reads_at_most_its_cap_and_says_how_many_it_left() {
    let h = Harness::new().await;
    let count = PASS_MAX_FILES + 5;
    let review = review_of(&h, count).await;
    bind_chat(&h, &review).await;
    let jobs = JobRuntime::new(h.database.clone());
    let model = FakeModel::new(|_| "[]".to_owned());
    jobs.register_all(vec![h
        .service
        .enable_pass(Arc::clone(&jobs), loader(Arc::clone(&model)))])
        .await;
    let (id, _) = ids(&review);

    let answer = h
        .service
        .start_ai_pass(&id, &Filter::default(), CHAT, false)
        .await
        .unwrap();

    assert_eq!(
        (answer.files, answer.not_covered),
        (u32::try_from(PASS_MAX_FILES).unwrap(), 5)
    );
    jobs.cancel(answer.job_id.as_deref().unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_second_pass_on_a_review_being_read_is_refused() {
    let run = running(
        12,
        FakeModel::slow(reviewer(keep_all), Duration::from_millis(200)),
    )
    .await;
    let first = run.start(true).await;

    let refused = run
        .h
        .service
        .start_ai_pass(&run.id, &Filter::default(), CHAT, true)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::InvalidState(text) if text.contains("already reading")),
        "{refused:?}"
    );
    run.h
        .service
        .cancel_ai_pass(first.job_id.as_deref().unwrap())
        .await
        .unwrap();
}

#[tokio::test]
async fn two_asks_at_the_same_moment_queue_one_pass() {
    let run = running(
        12,
        FakeModel::slow(reviewer(keep_all), Duration::from_millis(200)),
    )
    .await;
    let filter = Filter::default();
    let ask = || run.h.service.start_ai_pass(&run.id, &filter, CHAT, true);

    let (first, second) = tokio::join!(ask(), ask());

    let (started, refused): (Vec<_>, Vec<_>) = [first, second].into_iter().partition(Result::is_ok);
    assert_eq!((started.len(), refused.len()), (1, 1));
    assert_eq!(run.jobs.store().live(KIND).await.unwrap().len(), 1);
    let job_id = started[0].as_ref().unwrap().job_id.clone().unwrap();
    run.h.service.cancel_ai_pass(&job_id).await.unwrap();
}

#[tokio::test]
async fn a_chat_that_is_not_about_the_review_is_refused() {
    let run = running(12, FakeModel::new(reviewer(keep_all))).await;
    sqlx::query("INSERT INTO conversations (id, title) VALUES ('other', 'other')")
        .execute(&run.h.pool)
        .await
        .unwrap();

    let refused = run
        .h
        .service
        .start_ai_pass(&run.id, &Filter::default(), "other", true)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::InvalidInput(text) if text.contains("isn't about this review")),
        "{refused:?}"
    );
    assert!(run.jobs.store().live(KIND).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_filter_that_shows_nothing_is_refused_in_words() {
    let run = running(12, FakeModel::new(reviewer(keep_all))).await;
    let nothing = Filter {
        path_text: Some("no such path".to_owned()),
        ..Filter::default()
    };

    let refused = run
        .h
        .service
        .start_ai_pass(&run.id, &nothing, CHAT, true)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::InvalidInput(text) if text.contains("shows no files")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn without_a_job_runtime_a_large_change_is_refused_and_a_small_one_is_not() {
    let h = Harness::new().await;
    let review = review_of(&h, 12).await;
    let (id, _) = ids(&review);

    let refused = h
        .service
        .start_ai_pass(&id, &Filter::default(), CHAT, true)
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, AppError::InvalidState(text) if text.contains("isn't available")),
        "{refused:?}"
    );
    let few = Filter {
        path_text: Some("f1".to_owned()),
        ..Filter::default()
    };
    let answer = h
        .service
        .start_ai_pass(&id, &few, CHAT, true)
        .await
        .unwrap();
    assert_eq!(answer.mode, AiPassModeDto::Turn);
}

#[tokio::test]
async fn a_pass_that_is_cancelled_ends_where_it_is_and_what_it_wrote_stays() {
    let run = running(
        12,
        FakeModel::slow(reviewer(keep_all), Duration::from_millis(150)),
    )
    .await;
    let answer = run.start(false).await;
    let job_id = answer.job_id.unwrap();
    until("the first draft", || async {
        !run.drafts().await.is_empty()
    })
    .await;

    run.h.service.cancel_ai_pass(&job_id).await.unwrap();
    let job = run.finished(&job_id).await;

    assert_eq!(job.status, JobStatus::Cancelled);
    let written = run.drafts().await.len();
    assert!((1..12).contains(&written), "{written}");
}

#[tokio::test]
async fn deleting_a_review_cancels_the_pass_that_is_reading_it() {
    let run = running(
        12,
        FakeModel::slow(reviewer(keep_all), Duration::from_millis(150)),
    )
    .await;
    let answer = run.start(false).await;
    let job_id = answer.job_id.unwrap();
    until("the first draft", || async {
        !run.drafts().await.is_empty()
    })
    .await;

    run.h
        .service
        .delete(&RecordedThreads::default(), &run.id, false)
        .await
        .unwrap();
    let job = run.finished(&job_id).await;

    assert_eq!(job.status, JobStatus::Cancelled);
}

#[tokio::test]
async fn a_pass_that_stops_with_the_app_resumes_after_the_files_it_finished() {
    let model = FakeModel::slow(reviewer(keep_all), Duration::from_millis(150));
    let run = running(12, Arc::clone(&model)).await;
    let answer = run.start(false).await;
    let job_id = answer.job_id.unwrap();
    // The first call's files are finished once its checkpoint is saved.
    until("the first call's checkpoint", || async {
        run.jobs
            .store()
            .checkpoint(&job_id, "unit-000001")
            .await
            .unwrap()
            .is_some()
    })
    .await;

    // The app quits: the worker stops at its next cancellation point.
    run.jobs.close();
    run.jobs.drain().await;
    let stopped = run.jobs.store().get(&job_id).await.unwrap();
    assert!(!stopped.status.is_finished(), "{stopped:?}");
    let before = run.drafts().await.len();
    assert_eq!(before, 8, "the first call's eight files were drafted");

    // The next run of the app registers the kind again over the same database.
    let again = JobRuntime::new(run.h.database.clone());
    let failures = again
        .register_all(vec![run
            .h
            .service
            .enable_pass(Arc::clone(&again), loader(Arc::clone(&model)))])
        .await;
    assert!(failures.is_empty(), "{failures:?}");
    let started = Instant::now();
    let job = loop {
        let job = again.store().get(&job_id).await.unwrap();
        if job.status.is_finished() {
            break job;
        }
        assert!(started.elapsed() < WAIT, "{job:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    assert_eq!(job.status, JobStatus::Completed, "{job:?}");
    assert_eq!(model.reads(), 2, "the first eight were not read again");
    assert_eq!(run.drafts().await.len(), 12);
    assert!(
        job.progress_message
            .starts_with("Read 12 files in 2 model calls. Wrote 12 drafts"),
        "{}",
        job.progress_message
    );
}

#[tokio::test]
async fn a_pass_in_flight_is_in_the_activity_view_with_its_chat() {
    let run = running(
        12,
        FakeModel::slow(reviewer(keep_all), Duration::from_millis(300)),
    )
    .await;
    let answer = run.start(true).await;
    let job_id = answer.job_id.unwrap();

    let items = run.h.service.activity().await.unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, KIND);
    assert!(
        items[0].title.starts_with("Reviewing “"),
        "{}",
        items[0].title
    );
    assert_eq!(
        items[0].target,
        Some(ActivityTarget::Conversation {
            conversation: CHAT.to_owned()
        })
    );
    run.h.service.cancel_ai_pass(&job_id).await.unwrap();
    run.finished(&job_id).await;
    assert!(run.h.service.activity().await.unwrap().is_empty());
}

#[tokio::test]
async fn cancelling_a_job_that_does_not_exist_is_an_error() {
    let run = running(12, FakeModel::new(reviewer(keep_all))).await;

    let refused = run.h.service.cancel_ai_pass("no-such-job").await;

    assert!(refused.is_err());
}

fn params(id: &ReviewId, snapshot: &str, paths: &[&str], verify: bool) -> PassParams {
    PassParams {
        review: id.clone(),
        snapshot: SnapshotId::parse(snapshot).unwrap(),
        conversation_id: CHAT.to_owned(),
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
        verify,
        lens: None,
    }
}

/// A pass over `count` files, ready to step, with its review and chat.
async fn stepping(
    count: usize,
    model: &Arc<FakeModel>,
    verify: bool,
    resumed: PassSummary,
) -> (Harness, ReviewId, PassRun) {
    let h = Harness::new().await;
    let review = review_of(&h, count).await;
    bind_chat(&h, &review).await;
    let (id, round) = ids(&review);
    let paths: Vec<String> = (0..count).map(|n| format!("f{n}.rs")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(model) as Arc<dyn LLMPort>,
        params(&id, round.as_str(), &paths, verify),
        CancellationToken::new(),
        resumed,
    )
    .await
    .unwrap();
    (h, id, run)
}

#[tokio::test]
async fn a_pass_does_not_draft_what_the_review_already_has() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, mut run) = stepping(3, &model, false, PassSummary::default()).await;
    run.run_to_end().await.unwrap();
    assert_eq!(run.summary().drafted, 3);
    let review = h.service.get(&id).await.unwrap();
    let again = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(
            &id,
            &review.snapshot.id,
            &["f0.rs", "f1.rs", "f2.rs"],
            false,
        ),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await;
    let mut again = again.unwrap();

    again.run_to_end().await.unwrap();

    assert_eq!(
        (again.summary().drafted, again.summary().duplicates),
        (0, 3)
    );
    assert_eq!(h.service.discussions(&id, None).await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_pass_stops_when_the_review_moves_to_a_new_round() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, mut run) = stepping(3, &model, false, PassSummary::default()).await;
    // The review moves on before the pass has asked anything.
    let head = h
        .service
        .get(&id)
        .await
        .unwrap()
        .snapshot
        .head_commit
        .unwrap();
    let head = CommitId::parse(&head).unwrap();
    let next = h.repo.add_commit(
        Some(&head),
        &[
            ("f0.rs", "fn f0() {\n    let x = 0;\n    let y = 1;\n}\n"),
            ("f1.rs", "fn f1() {\n    let x = 1;\n}\n"),
            ("f2.rs", "fn f2() {\n    let x = 2;\n}\n"),
        ],
    );
    h.repo.set_branch("feat", &next);
    h.service.refresh(&id).await.unwrap();

    let step = run.next_unit().await.unwrap().unwrap();

    assert!(step.finished.is_empty());
    assert_eq!(run.stop(), Some(Stop::RoundReplaced(2)));
    assert!(
        model.asked().is_empty(),
        "nothing was asked about a round that is gone"
    );
    assert!(run.next_unit().await.unwrap().is_none());
}

#[tokio::test]
async fn a_pass_stops_at_its_call_limit_counting_what_an_earlier_attempt_made() {
    let model = FakeModel::new(reviewer(keep_all));
    let resumed = PassSummary {
        calls: PASS_MAX_CALLS,
        ..PassSummary::default()
    };
    let (_h, _id, mut run) = stepping(3, &model, true, resumed).await;

    run.run_to_end().await.unwrap();

    assert_eq!(run.stop(), Some(Stop::CallLimit));
    assert!(model.asked().is_empty());
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_counted_and_the_rest_are_still_reviewed() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, _) = stepping(2, &model, false, PassSummary::default()).await;
    let review = h.service.get(&id).await.unwrap();
    let mut run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(&id, &review.snapshot.id, &["gone.rs", "f0.rs"], false),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await
    .unwrap();

    run.run_to_end().await.unwrap();
    let rest = run.rest();

    assert_eq!(run.summary().unreadable_files, 1);
    assert_eq!(run.summary().reviewed, 1);
    assert_eq!(run.summary().drafted, 1);
    assert!(
        rest.finished.is_empty(),
        "everything was reported by a step"
    );
}

#[tokio::test]
async fn a_comment_on_a_file_that_was_not_in_the_call_is_refused() {
    let model = FakeModel::new(|_| {
        r#"[{"path": "elsewhere.rs", "start_line": 2, "comment": "Over there."},
            {"start_line": 2, "comment": "Which file?"}]"#
            .to_owned()
    });
    let (_h, _id, mut run) = stepping(2, &model, false, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    let summary = run.summary();
    assert_eq!((summary.drafted, summary.refused), (0, 2));
    assert!(
        summary
            .refusals
            .iter()
            .any(|why| why.contains("elsewhere.rs")),
        "{:?}",
        summary.refusals
    );
    assert!(
        summary
            .refusals
            .iter()
            .any(|why| why.contains("did not say which file")),
        "{:?}",
        summary.refusals
    );
}

/// A review of one file, `big.rs`, whose changes are too many for one call: 600
/// lines with every tenth changed, which the pass reads in two pieces.
async fn a_file_read_in_pieces(model: &Arc<FakeModel>) -> (Harness, PassRun) {
    let line =
        |n: usize, changed: bool| format!("let value_{n} = {};\n", if changed { n + 1 } else { n });
    let base: String = (0..600).map(|n| line(n, false)).collect();
    let head: String = (0..600).map(|n| line(n, n % 10 == 0)).collect();
    let h = Harness::new().await;
    let c1 = h.repo.add_commit(None, &[("big.rs", base.as_str())]);
    let c2 = h.repo.add_commit(Some(&c1), &[("big.rs", head.as_str())]);
    h.repo.set_branch("main", &c1);
    h.repo.set_branch("feat", &c2);
    let review = h.service.create(&h.root, feat(), None).await.unwrap();
    bind_chat(&h, &review).await;
    let (id, round) = ids(&review);
    let run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(model) as Arc<dyn LLMPort>,
        params(&id, round.as_str(), &["big.rs"], false),
        CancellationToken::new(),
        PassSummary::default(),
    )
    .await
    .unwrap();
    (h, run)
}

#[tokio::test]
async fn a_file_read_in_pieces_is_unanswered_when_any_piece_was() {
    let answers = Arc::new(AtomicUsize::new(0));
    let model = FakeModel::new({
        let answers = Arc::clone(&answers);
        // The first piece's answer cannot be read, even asked again; the second's can.
        move |_| {
            if answers.fetch_add(1, Ordering::SeqCst) < 2 {
                "I could not say.".to_owned()
            } else {
                "[]".to_owned()
            }
        }
    });
    let (_h, mut run) = a_file_read_in_pieces(&model).await;

    run.run_to_end().await.unwrap();

    let summary = run.summary();
    assert_eq!(model.reads(), 3, "the first piece twice, the second once");
    assert_eq!((summary.reviewed, summary.unanswered_files), (0, 1));
}

#[tokio::test]
async fn a_finished_file_is_not_held_by_the_run() {
    let model = FakeModel::new(|_| "[]".to_owned());
    let (_h, mut run) = a_file_read_in_pieces(&model).await;

    let first = run.next_unit().await.unwrap().unwrap();
    assert!(first.finished.is_empty(), "the file has a piece to come");
    assert_eq!(run.held(), 1);
    run.run_to_end().await.unwrap();

    assert_eq!(run.summary().reviewed, 1);
    assert_eq!(run.held(), 0);
}

#[tokio::test]
async fn a_finding_the_model_lists_twice_is_drafted_once() {
    let model = FakeModel::new(|ask| {
        let path = files_asked(&ask.question).remove(0);
        let one = format!(
            r#"{{"path": "{path}", "side": "head", "start_line": 2, "end_line": 2, "kind": "must_fix", "comment": "`let x = 0;` is never used."}}"#
        );
        format!("[{one},{one}]")
    });
    let (h, id, mut run) = stepping(1, &model, false, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    assert_eq!((run.summary().drafted, run.summary().duplicates), (1, 1));
    assert_eq!(h.service.discussions(&id, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn many_drafts_are_checked_a_few_at_a_time() {
    let model = FakeModel::new(|ask| {
        if ask.is_a_check() {
            let drafts = ask.question.matches("\n[").count();
            let verdicts: Vec<String> = (1..=drafts)
                .map(|n| format!(r#"{{"n": {n}, "keep": true}}"#))
                .collect();
            format!("[{}]", verdicts.join(","))
        } else {
            let comments: Vec<String> = (0..10)
                .map(|n| {
                    format!(
                        r#"{{"path": "f0.rs", "side": "head", "start_line": 2, "end_line": 2, "comment": "`let x = 0;` is never used ({n})."}}"#
                    )
                })
                .collect();
            format!("[{}]", comments.join(","))
        }
    });
    let (_h, _id, mut run) = stepping(1, &model, true, PassSummary::default()).await;

    run.run_to_end().await.unwrap();

    assert_eq!(run.summary().drafted, 10);
    assert_eq!(model.checks(), 2, "eight drafts, then the two left");
}

#[tokio::test]
async fn a_cancelled_run_takes_no_further_step() {
    let model = FakeModel::new(reviewer(keep_all));
    let (h, id, _) = stepping(2, &model, false, PassSummary::default()).await;
    let review = h.service.get(&id).await.unwrap();
    let cancel = CancellationToken::new();
    let mut run = PassRun::open(
        Arc::clone(&h.service),
        Arc::clone(&model) as Arc<dyn LLMPort>,
        params(&id, &review.snapshot.id, &["f0.rs", "f1.rs"], false),
        cancel.clone(),
        PassSummary::default(),
    )
    .await
    .unwrap();
    cancel.cancel();

    let stopped = run.next_unit().await;

    assert!(
        matches!(stopped, Err(AppError::Cancelled(_))),
        "{stopped:?}"
    );
    assert!(model.asked().is_empty());
}
