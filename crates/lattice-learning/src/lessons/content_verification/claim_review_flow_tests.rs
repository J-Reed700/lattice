//! The claim review end to end (§6, §12), over a real database and job
//! store: a claim the Verifier disputes waits for the user in a completed
//! job (a failure of the job's own checks never does, claim classes design
//! §3.2); the user attaches a page that supports it (or confirms it), Resume
//! continues the job, the pass takes the user's resolution without asking the
//! model again, and the lesson publishes. Resume with nothing changed is
//! refused.

use super::audit_flow_tests::{opt_in, AuditingModel, FakeVerifier};
use super::claim_ledger_tests::{prepare, waiting, Figures};
use super::*;
use crate::curriculum::LearningGenerationJobStatus;
use crate::curriculum_repository::LearningCurriculumRepository;
use crate::dto::{
    LearningBlockDto, LearningBlockKind, LearningPreparation, PreparedLearningLesson,
};
use crate::lessons::claim_reviews::attach::{attach, AttachDeps, AttachRequest, Evidence};
use crate::lessons::claim_reviews::checker_examples::CheckerExamples;
use crate::lessons::claim_reviews::dto::ClaimActionRequestDto;
use crate::lessons::claim_reviews::repository::ClaimReviewRepository;
use crate::lessons::claim_reviews::service::{ClaimReviewService, NOTHING_CHANGED};
use crate::lessons::verifier_audit::lesson;
use crate::repository::LearningRepository;
use async_trait::async_trait;
use lattice_core::application::contracts::web::{
    FetchUrlContentOutput, WebSearchInput, WebSearchOutput,
};
use lattice_core::application::ports::{
    ClaimReviewStore, LibraryDocumentText, LibraryPassageHit, LibraryPassagesPort,
    ReferenceSnapshot, ReferenceSnapshotPort, WebServiceTrait,
};
use lattice_core::domain::learning::claim_review::{ClaimId, ClaimState, LessonReviewState};
use lattice_core::shared::persistence::Database;
use std::sync::atomic::{AtomicUsize, Ordering};

const PAGE_URL: &str = "https://docs.example.org/csv/dictreader-buffering";

/// The figures fixture (a judge that never supports a figure, repairs that
/// trade one figure for another), except that a claim a passage states word
/// for word is supported: the page the user attaches. Counts every claim
/// judgement, so a check the pass reuses is seen not to reach the model.
pub(super) struct Supporting {
    figures: Figures,
    judged: AtomicUsize,
}

impl Supporting {
    pub(super) fn new() -> Self {
        Self {
            figures: Figures::new(),
            judged: AtomicUsize::new(0),
        }
    }

    pub(super) fn judged(&self) -> usize {
        self.judged.load(Ordering::Relaxed)
    }

    async fn respond(&self, prompt: &str) -> Result<String> {
        let judged = prompt
            .strip_prefix("Source passages:\n")
            .and_then(|rest| rest.split_once("\n\nClaim: "));
        if let Some((evidence, rest)) = judged {
            let claim = rest.lines().next().unwrap_or_default();
            self.judged.fetch_add(1, Ordering::Relaxed);
            let stating = evidence
                .split("[passage-")
                .skip(1)
                .find(|passage| passage.contains(claim))
                .and_then(|passage| passage.split(']').next());
            if let Some(id) = stating {
                return Ok(format!(
                    "supported\nReason: The added page states this.\nSource quote: {claim}\nSource passage: passage-{id}"
                ));
            }
        }
        self.figures.respond(prompt).await
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for Supporting {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut replies = Vec::new();
        for prompt in fixture_prompts(request) {
            replies.push(self.respond(&prompt).await?);
        }
        Ok(fixture_completion(request, replies))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Supporting {
    fn model_name(&self) -> &str {
        self.figures.model_name()
    }

    fn max_context_tokens(&self) -> usize {
        self.figures.max_context_tokens()
    }

    fn enforces(
        &self,
        schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        self.figures.enforces(schema)
    }
}

impl lattice_core::application::ports::TokenCounting for Supporting {
    fn count_tokens(&self, text: &str) -> usize {
        self.figures.count_tokens(text)
    }
}

impl lattice_core::application::ports::BackendTelemetry for Supporting {}

impl lattice_core::application::ports::PromptCacheControl for Supporting {}

/// The page the user links.
struct Page {
    content: String,
}

#[async_trait]
impl WebServiceTrait for Page {
    async fn search_web(&self, _input: &WebSearchInput) -> Result<WebSearchOutput> {
        Err(AppError::ServiceNotAvailable(
            "no search in this fixture".into(),
        ))
    }
    async fn fetch_url_content(&self, url: &str) -> Result<FetchUrlContentOutput> {
        self.fetch_reference_content(url).await
    }
    async fn fetch_reference_content(&self, url: &str) -> Result<FetchUrlContentOutput> {
        Ok(FetchUrlContentOutput {
            url: url.into(),
            title: Some("DictReader internals".into()),
            content: self.content.clone(),
            content_truncated: false,
            word_count: self.content.split_whitespace().count(),
            fetch_time_ms: 1.0,
            content_type: Some("text/html".into()),
            from_cache: false,
            read_via: Default::default(),
        })
    }
    fn validate_url(&self, _url: &str) -> Result<()> {
        Ok(())
    }
}

/// Every frozen copy is ready at once.
struct Frozen;

#[async_trait]
impl ReferenceSnapshotPort for Frozen {
    async fn request(&self, _url: &str, _retry: bool) -> Result<ReferenceSnapshot> {
        Ok(ReferenceSnapshot::Ready {
            sha256: "frozen".into(),
        })
    }
    async fn status(&self, _url: &str) -> Result<Option<ReferenceSnapshot>> {
        Ok(None)
    }
}

/// A library with no documents.
struct NoLibrary;

#[async_trait]
impl LibraryPassagesPort for NoLibrary {
    fn model_identity(&self) -> String {
        "none".into()
    }
    async fn document_text(&self, _document_id: &str) -> Result<Option<LibraryDocumentText>> {
        Ok(None)
    }
    async fn search(
        &self,
        _query: &str,
        _document_ids: &HashSet<String>,
        _limit: usize,
    ) -> Result<Vec<LibraryPassageHit>> {
        Ok(Vec::new())
    }
}

/// A course whose lesson waits for the user's review, its job completed: the
/// Verifier disputes the one claim the local checker verified (§14.5).
pub(super) struct Waiting {
    pub(super) db: Database,
    pub(super) jobs: LearningCurriculumRepository,
    pub(super) program_id: String,
    pub(super) lesson_id: String,
    pub(super) job_id: String,
}

impl Waiting {
    /// The disputed claim: verified by the local checker, then called
    /// unsupported by the Verifier the course opted into, the one way a job
    /// leaves a claim to the user (claim classes design §3.2); the job
    /// completes as the worker completes it (§6.1). The audit stays on, so a
    /// pass that resumes the job runs under a Verifier (`run_and_publish_audited`).
    pub(super) async fn new(model: &Supporting) -> Result<Self> {
        let course = Self::course().await?;
        course.hold(model).await?;
        Ok(course)
    }

    /// The course, its lesson not prepared yet.
    pub(super) async fn course() -> Result<Self> {
        let db = Database::new(crate::tests::pool().await?);
        let (jobs, job_id, lesson_id) = batch_scheduler_tests::setup(&db).await?;
        let program_id = jobs.job(&job_id).await?.program_id;
        install_source(&db, &program_id, SOURCE).await?;
        Ok(Self {
            db,
            jobs,
            program_id,
            lesson_id,
            job_id,
        })
    }

    /// Prepares the lesson until the Verifier's dispute leaves its claim to
    /// the user, and completes the job as the worker does.
    pub(super) async fn hold(&self, model: &Supporting) -> Result<()> {
        opt_in(self, true).await?;
        let verifier = AuditingModel::new("unsupported");
        let references = self.references().await?;
        let error = lesson::scope(
            Some(FakeVerifier::local(&verifier)),
            prepare(
                &self.db,
                &self.jobs,
                &self.job_id,
                &self.lesson_id,
                model,
                Some(candidate(GOOD).to_string()),
                &references,
            ),
        )
        .await
        .err()
        .unwrap()
        .to_string();
        assert!(
            error.starts_with("Needs your review: 1 statement"),
            "{error}"
        );
        let held = held_for_review(&self.db, &self.lesson_id, &self.job_id)
            .await?
            .unwrap();
        let (result_ref, message) = review_outcome(&[held]);
        assert!(
            JobStore::new(self.db.clone())
                .complete(&self.job_id, &result_ref, &message)
                .await?
        );
        Ok(())
    }

    pub(super) async fn references(&self) -> Result<Vec<LearningSourceDto>> {
        LearningRepository::new(self.db.clone())
            .verification_sources(&self.program_id)
            .await
    }

    pub(super) async fn revision(&self) -> Result<i64> {
        Ok(LearningRepository::new(self.db.clone())
            .get(&self.program_id)
            .await?
            .summary
            .revision)
    }

    pub(super) fn service(&self) -> ClaimReviewService {
        ClaimReviewService::new(self.db.clone())
    }

    pub(super) async fn resume(&self) -> Result<crate::curriculum::LearningGenerationJob> {
        self.service()
            .resume(
                &self.program_id,
                &self.lesson_id,
                self.revision().await?,
                uuid::Uuid::new_v4().to_string(),
            )
            .await
    }

    /// Runs the resumed attempt's pass, then publishes the lesson as the
    /// worker does once every claim is resolved.
    pub(super) async fn run_and_publish(
        &self,
        model: &Supporting,
        job_id: &str,
    ) -> Result<PreparedLearningLesson> {
        assert!(JobStore::new(self.db.clone())
            .claim(job_id)
            .await?
            .is_some());
        let (raw, report) = prepare(
            &self.db,
            &self.jobs,
            job_id,
            &self.lesson_id,
            model,
            None,
            &self.references().await?,
        )
        .await?;
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        let candidate: Value = serde_json::from_str(&raw)?;
        let mut lesson = PreparedLearningLesson {
            blocks: candidate["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| {
                    LearningBlockDto::new(
                        LearningBlockKind::Explanation,
                        block["title"].as_str().unwrap().into(),
                        block["body"].as_str().unwrap().into(),
                        Vec::new(),
                        Vec::new(),
                    )
                })
                .collect(),
            questions: Vec::new(),
            keys: Vec::new(),
            verification: None,
        };
        report.cite_user_evidence(&mut lesson);
        lesson.verification = Some(report.bind(&self.lesson_id, &lesson)?);
        self.jobs.seed_accepted(&self.program_id).await?;
        self.jobs
            .publish_prepared(
                job_id,
                self.revision().await?,
                &[(self.lesson_id.clone(), lesson.clone())],
                &[],
                None,
            )
            .await?;
        Ok(lesson)
    }

    /// `run_and_publish` under a Verifier that agrees with every claim: the
    /// audit the course opted into runs and lets the lesson publish.
    pub(super) async fn run_and_publish_audited(
        &self,
        model: &Supporting,
        job_id: &str,
    ) -> Result<PreparedLearningLesson> {
        let verifier = AuditingModel::new("supported");
        lesson::scope(
            Some(FakeVerifier::local(&verifier)),
            self.run_and_publish(model, job_id),
        )
        .await
    }

    pub(super) async fn assert_published(&self, job_id: &str) -> Result<()> {
        let program = LearningRepository::new(self.db.clone())
            .get(&self.program_id)
            .await?;
        let lesson = program
            .modules
            .iter()
            .flat_map(|module| &module.lessons)
            .find(|lesson| lesson.id == self.lesson_id)
            .unwrap();
        assert_eq!(lesson.preparation, LearningPreparation::Ready);
        assert_eq!(
            self.jobs.job(job_id).await?.status,
            LearningGenerationJobStatus::Completed
        );
        let review = ClaimReviewRepository::new(self.db.clone())
            .load(&self.lesson_id)
            .await?
            .review
            .unwrap();
        assert_eq!(review.state, LessonReviewState::Ready);
        assert_eq!(review.job_id, job_id);
        Ok(())
    }
}

#[tokio::test]
async fn evidence_the_user_links_resolves_the_claim_and_resume_publishes_the_lesson() -> Result<()>
{
    let model = Supporting::new();
    let course = Waiting::new(&model).await?;

    // The needs-review end state: a completed job naming the lesson, and the
    // review row saying it waits (§6.1).
    let stopped = course.jobs.job(&course.job_id).await?;
    assert_eq!(stopped.status, LearningGenerationJobStatus::Completed);
    let held_ref = format!("needs_review:{}", course.lesson_id);
    assert_eq!(stopped.result_id.as_deref(), Some(held_ref.as_str()));
    let store = ClaimReviewRepository::new(course.db.clone());
    let ledger = store.load(&course.lesson_id).await?;
    assert_eq!(
        ledger.review.as_ref().unwrap().state,
        LessonReviewState::NeedsReview
    );
    let claim = waiting(&ledger.claims)[0];
    let claim_id: ClaimId = claim.claim_id().clone();

    // The user links a page that states the claim; the check supports it.
    let page = Page {
        content: format!(
            "The csv module reads a file through an iterator. {} This holds in the current release.",
            claim.statement()
        ),
    };
    let report = attach(
        &AttachDeps {
            database: &course.db,
            store: &store,
            web: &page,
            snapshots: &Frozen,
            documents: &NoLibrary,
            courses: None,
            llm: &model,
            job_id: None,
        },
        AttachRequest {
            program_id: &course.program_id,
            lesson_id: &course.lesson_id,
            claim_id: &claim_id,
            expected_revision: ledger.revision,
            evidence: Evidence::Link {
                url: PAGE_URL.into(),
            },
        },
    )
    .await?;
    let version = report.source.unwrap().source_version_id;
    let ledger = store.load(&course.lesson_id).await?;
    let entry = ledger
        .claims
        .iter()
        .find(|entry| *entry.claim_id() == claim_id)
        .unwrap();
    assert!(
        matches!(entry.state(), ClaimState::ResolvedByEvidence { source_version_id, .. } if *source_version_id == version),
        "{:?}",
        entry.state()
    );
    // The card shows what was compared. The local checker flagged nothing,
    // so the evidence overturns no flag and gives no labelled example (§15).
    let shown = store.shown_passages(&course.lesson_id).await?;
    assert!(shown[&claim_id]
        .iter()
        .any(|passage| passage.source_version_id == version));
    let examples = CheckerExamples::new(course.db.clone()).list(None).await?;
    assert!(examples.is_empty(), "{examples:?}");
    assert!(
        course
            .service()
            .changed_since_stop(&course.lesson_id)
            .await?
    );

    // Resume continues the completed job for the held lesson.
    let next = course.resume().await?;
    assert_eq!(next.status, LearningGenerationJobStatus::Pending);
    assert_eq!(
        next.retry_of_job_id.as_deref(),
        Some(course.job_id.as_str())
    );
    assert_eq!(next.progress_total, 1);

    // The pass takes the attached check as the claim's receipt, and the
    // lesson cites the page on the claim's section (§5.4).
    let judged = model.judged();
    let lesson = course.run_and_publish_audited(&model, &next.id).await?;
    assert_eq!(
        model.judged(),
        judged,
        "the resolved claim is not rechecked"
    );
    assert!(lesson.blocks[0].source_ids.contains(&version));
    course.assert_published(&next.id).await
}

#[tokio::test]
async fn a_confirmed_claim_publishes_on_resume_without_a_check() -> Result<()> {
    let model = Supporting::new();
    let course = Waiting::new(&model).await?;
    let ledger = ClaimReviewRepository::new(course.db.clone())
        .load(&course.lesson_id)
        .await?;
    let claim = waiting(&ledger.claims)[0].claim_id().0.clone();
    course
        .service()
        .resolve(
            &course.lesson_id,
            &claim,
            ClaimActionRequestDto::Confirm {
                note: None,
                source_version_ids: Vec::new(),
            },
            ledger.revision.0,
        )
        .await?;
    // The Verifier flagged it, the local checker passed it: no example of the
    // local checker's.
    let examples = CheckerExamples::new(course.db.clone()).list(None).await?;
    assert!(examples.is_empty(), "{examples:?}");

    let next = course.resume().await?;
    assert_eq!(
        next.retry_of_job_id.as_deref(),
        Some(course.job_id.as_str())
    );
    let judged = model.judged();
    let lesson = course.run_and_publish_audited(&model, &next.id).await?;
    assert_eq!(model.judged(), judged, "a confirmed claim is not rechecked");
    let report = lesson.verification.unwrap();
    assert!(report.findings.iter().any(|finding| matches!(
        finding.resolution,
        Some(resolution::Resolution::Confirmed { .. })
    )));
    course.assert_published(&next.id).await
}

#[tokio::test]
async fn resume_with_nothing_changed_is_refused_and_starts_nothing() -> Result<()> {
    let model = Supporting::new();
    let course = Waiting::new(&model).await?;
    assert!(
        !course
            .service()
            .changed_since_stop(&course.lesson_id)
            .await?
    );
    let review = course
        .service()
        .review(&course.program_id, &course.lesson_id)
        .await?
        .expect("the held lesson has a review");
    assert!(
        !review.changed_since_stop,
        "the panel keeps Resume disabled"
    );
    assert!(
        course
            .service()
            .review(&course.program_id, "no-pass-yet")
            .await?
            .is_none(),
        "no review before the first pass is null, not an error"
    );

    let refused = course.resume().await.unwrap_err();
    assert!(
        matches!(&refused, AppError::InvalidState(message) if message == NOTHING_CHANGED),
        "{refused}"
    );
    let jobs = course.jobs.jobs(&course.program_id).await?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, course.job_id);
    assert_eq!(jobs[0].status, LearningGenerationJobStatus::Completed);
    Ok(())
}

#[tokio::test]
async fn changing_the_checker_unlocks_the_held_review_and_continues_its_job() -> Result<()> {
    let model = Supporting::new();
    let course = Waiting::new(&model).await?;
    let same = course
        .service()
        .with_checker_model(Some(model.model_name().into()));
    assert!(!same.changed_since_stop(&course.lesson_id).await?);
    let changed = course
        .service()
        .with_checker_model(Some("new-learning-checker".into()));
    let view = changed
        .review(&course.program_id, &course.lesson_id)
        .await?
        .unwrap();
    assert!(
        view.changed_since_stop,
        "the button recognizes the configured checker change"
    );
    let next = changed
        .resume(
            &course.program_id,
            &course.lesson_id,
            course.revision().await?,
            uuid::Uuid::new_v4().to_string(),
        )
        .await?;
    assert_eq!(next.status, LearningGenerationJobStatus::Pending);
    assert_eq!(
        next.retry_of_job_id.as_deref(),
        Some(course.job_id.as_str())
    );
    let ledger = ClaimReviewRepository::new(course.db.clone())
        .load(&course.lesson_id)
        .await?;
    assert!(
        ledger
            .claims
            .iter()
            .flat_map(|entry| entry.events())
            .all(|record| record.provenance.actor
                != lattice_core::domain::learning::claim_review::Actor::User),
        "no invented user resolution was needed"
    );
    Ok(())
}

/// The repair loop's invariant and bound (claim sources design §12), over
/// the confinement, the identity rules and the ledger the pass uses.
mod loop_bound {
    use super::super::*;
    use lattice_core::domain::learning::claim_review::{
        text_sha256, Actor, Check, CheckResult, Checker, ClaimEvent, ClaimId, ClaimLedgerEntry,
        ClaimLocation, ClaimState, EventProvenance, EvidenceFingerprint, EvidenceSeen,
        RepairOutcome, UnitKind, VerdictKind, MACHINE_ATTEMPTS,
    };

    const MODEL: &str = "loop-fixture";
    const WINDOW: usize = 32_768;
    const VERIFIED: &str = "Water boils at 100 °C at sea level.";
    const ALSO_VERIFIED: &str = "Ice melts at 0 °C.";
    const FAILED: &str = "Salt lowers the boiling point a lot.";
    const FIXED: &str = "Salt raises the boiling point slightly.";

    fn machine(at: i64) -> EventProvenance {
        EventProvenance {
            actor: Actor::Machine,
            at,
            job_id: None,
            app_version: "fixture".into(),
            checker_model: Some(MODEL.into()),
        }
    }

    fn seen() -> Vec<EvidenceSeen> {
        vec![EvidenceSeen {
            source_version_id: "v1".into(),
            start_byte: 0,
            end_byte: 10,
            text_sha256: text_sha256("v1"),
        }]
    }

    fn check(kind: Option<VerdictKind>) -> ClaimEvent {
        ClaimEvent::Checked(Check {
            checker: Checker::Local {
                model: MODEL.into(),
            },
            result: match kind {
                None => CheckResult::Supported {
                    source_version_id: "v1".into(),
                    supporting_quote: "boils".into(),
                },
                Some(kind) => CheckResult::Failed { kind },
            },
            reason: "compared".into(),
            fingerprint: EvidenceFingerprint::of("fixture-v1", MODEL, &seen()),
            evidence: seen(),
            window_tokens: WINDOW,
        })
    }

    fn claim(id: &str, sentence: &str, body: &str, kind: Option<VerdictKind>) -> ClaimLedgerEntry {
        let mut entry = ClaimLedgerEntry::extracted(
            ClaimId(id.into()),
            machine(1),
            ClaimLocation::locate(0, UnitKind::Block, "body", sentence, body),
            sentence.into(),
        )
        .unwrap();
        entry.append(machine(2), check(kind)).unwrap();
        entry
    }

    fn rewrite(attempt: u8, escalated: bool) -> ClaimEvent {
        ClaimEvent::RepairAttempted {
            attempt,
            escalated,
            before: FAILED.into(),
            after: Some(FIXED.into()),
            outcome: RepairOutcome::Rewritten,
            goal: None,
        }
    }

    fn left(entry: &ClaimLedgerEntry) -> u8 {
        match entry.state() {
            ClaimState::Open {
                machine_attempts_left,
                ..
            } => *machine_attempts_left,
            _ => 0,
        }
    }

    #[tokio::test]
    async fn a_repair_pass_touches_only_the_failed_sentences() -> Result<()> {
        use super::super::acceptance_switch_tests::{node_of, walk, REWRITING};
        use super::super::claim_ledger_tests::{
            check_findings, identify_findings, only_passage, pass_report, passage_finding, sourced,
        };
        use lattice_core::domain::learning::claim_review::Class;
        const SOURCE: &str = "Pure water boils at 100 °C at sea level; ice melts at 0 °C.";
        const BOILS: &str = "At sea level, water boils at 100 °C.";
        let lesson = |body: &str| json!({"blocks":[{"kind":"explanation","title":"Boiling","body":body,"rubric":[]}],"questions":[]});
        let body = format!("{VERIFIED} {ALSO_VERIFIED} {FAILED}");
        // One inventory passage holds all three claims: a pass that quoted
        // whole passages stored it as each one's quote, and the ledger
        // locates each claim to its own sentence.
        assert_eq!(only_passage(&body), body);
        let model = Model::new();
        let mut ledger = claim_ledger::ClaimLedger::open(&model, "{}").await?;
        let before = lesson(&body);
        let report = pass_report(sourced(vec![
            passage_finding(&body, BOILS, true, SOURCE),
            passage_finding(&body, ALSO_VERIFIED, true, SOURCE),
            passage_finding(
                &body,
                "Salt lowers water's boiling point a lot.",
                false,
                SOURCE,
            ),
        ]));
        let ids = identify_findings(&mut ledger, &before, &report).await?;
        check_findings(&mut ledger, &ids, &report.findings).await?;
        walk(&mut ledger, &ids[2], Class::Sourced, &REWRITING).await?;
        let quotes: Vec<String> = ids
            .iter()
            .map(|id| ledger.entry(id).unwrap().location().quote.clone())
            .collect();
        assert_eq!(quotes, [VERIFIED, ALSO_VERIFIED, FAILED]);
        let target = ids[2].clone();
        let claim_ledger::Decision::Repair(targets) = ledger.decide(&StandardPolicy::new(), &[])
        else {
            panic!("the failed claim is repaired");
        };
        assert_eq!(targets, std::slice::from_ref(&target));
        ledger
            .begin_repairs(&StandardPolicy::new(), &before, &targets)
            .await?;
        let verified: Vec<ClaimLedgerEntry> = ids[..2]
            .iter()
            .map(|id| ledger.entry(id).unwrap().clone())
            .collect();

        // The scripted repair also rewords a verified sentence.
        let repaired = json!({
            "kind": "explanation",
            "title": "Boiling",
            "body": format!("Water boils at 100 degrees at sea level. {ALSO_VERIFIED} {FIXED}"),
            "rubric": [],
        });
        let confined = confine(
            &before["blocks"][0],
            &repaired,
            &Protected::of_claims(&ledger, &targets),
            &Protected::of_ledger(&ledger, &targets),
        )
        .unwrap()
        .section;
        let after = confined["body"].as_str().unwrap().to_owned();
        assert_eq!(after, format!("{VERIFIED} {ALSO_VERIFIED} {FIXED}"));

        // The pass after the repair, its claims again from one passage.
        let checks = |ledger: &claim_ledger::ClaimLedger| -> usize {
            ids.iter()
                .map(|id| {
                    ledger
                        .entry(id)
                        .unwrap()
                        .events()
                        .iter()
                        .filter(|record| matches!(record.event, ClaimEvent::Checked(_)))
                        .count()
                })
                .sum()
        };
        let checked = checks(&ledger);
        let report = pass_report(vec![
            passage_finding(&after, BOILS, true, SOURCE),
            passage_finding(&after, ALSO_VERIFIED, true, SOURCE),
            passage_finding(
                &after,
                "Salt raises water's boiling point slightly.",
                false,
                SOURCE,
            ),
        ]);
        let ids_after = identify_findings(&mut ledger, &lesson(&after), &report).await?;
        // The pass checks the target alone.
        check_findings(&mut ledger, &ids_after[2..], &report.findings[2..]).await?;

        // The verified claims keep their ids, states and bases, and nothing
        // is recorded for them; the target continues at its class's post-rewrite
        // node, and its check is the pass's only one.
        assert_eq!(ledger.finding_claims(), ids.as_slice());
        for entry in &verified {
            assert_eq!(ledger.entry(entry.claim_id()).unwrap(), entry);
        }
        assert_eq!(checks(&ledger), checked + 1, "one model check in the pass");
        let target = ledger.entry(&target).unwrap();
        assert_eq!(target.location().quote, FIXED);
        assert_eq!(node_of(&ledger, &ids[2]), Some("s.final"));
        Ok(())
    }

    #[test]
    fn the_machine_attempt_budget_never_grows_across_passes() {
        let body = format!("{FAILED} {FAILED}");
        let unsupported = || Some(VerdictKind::Unsupported);
        let mut rewritten = claim("a", FAILED, &body, unsupported());
        let mut split = claim("b", FAILED, &body, unsupported());
        let total = |entries: &[&ClaimLedgerEntry]| -> u32 {
            entries.iter().map(|entry| u32::from(left(entry))).sum()
        };
        let mut sums = vec![total(&[&rewritten, &split])];

        // Pass 1: `a` is rewritten; `b` is split, its child born with what
        // `b` has left after this attempt.
        for entry in [&mut rewritten, &mut split] {
            entry.append(machine(3), rewrite(1, false)).unwrap();
            entry.append(machine(4), check(unsupported())).unwrap();
        }
        let mut child = ClaimLedgerEntry::extracted(
            ClaimId("b-child".into()),
            machine(3),
            ClaimLocation::locate(0, UnitKind::Block, "body", FIXED, FIXED),
            FIXED.into(),
        )
        .unwrap();
        child
            .append(
                machine(3),
                ClaimEvent::BornOfRepair {
                    parent: ClaimId("b".into()),
                    attempts_left: MACHINE_ATTEMPTS - 1,
                },
            )
            .unwrap();
        child.append(machine(4), check(unsupported())).unwrap();
        sums.push(total(&[&rewritten, &split, &child]));

        // Pass 2: every claim's last attempt.
        for entry in [&mut rewritten, &mut split, &mut child] {
            entry.append(machine(5), rewrite(2, true)).unwrap();
            entry.append(machine(6), check(unsupported())).unwrap();
        }
        sums.push(total(&[&rewritten, &split, &child]));

        assert!(
            sums.windows(2).all(|pair| pair[1] < pair[0]),
            "the budget falls every pass: {sums:?}"
        );
        assert_eq!(sums.last(), Some(&0));
        assert!([&rewritten, &split, &child]
            .iter()
            .all(|entry| entry.state().awaits_user()));
    }
}
