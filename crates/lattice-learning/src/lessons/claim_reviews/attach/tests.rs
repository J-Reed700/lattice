//! Attaching evidence end to end over a real database, against an
//! in-memory ledger, a scripted web, frozen-copy service and judge (§5.4,
//! §12): the link failures of the §5.4 table (fixture
//! `fixtures/attach_link_failures.json`), a supporting and a contradicting
//! source, the other open claims, dedupe, provenance and the frozen copy;
//! and a source added on the Sources tab, checked for the waiting claims
//! (`recheck`, UI design §5.3).

use std::collections::HashSet;
use std::sync::Mutex;

use async_trait::async_trait;
use lattice_core::application::contracts::web::{
    FetchUrlContentOutput, WebSearchInput, WebSearchOutput,
};
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::application::ports::{
    ClaimReviewStore, LLMPort, LibraryDocumentText, LibraryPassageHit, LibraryPassagesPort,
    ReferenceSnapshot, ReferenceSnapshotPort, WebServiceTrait,
};
use lattice_core::domain::learning::claim_review::{
    Actor, AttachOutcome, Check, CheckResult, Checker, ClaimEvent, ClaimId, ClaimLedgerEntry,
    ClaimLocation, ClaimState, EventProvenance, EvidenceFingerprint, Ledger, LessonReview,
    Revision, SourceAddedBy, UnitKind, UserAction, VerdictKind,
};
use lattice_core::shared::error::{AppError, Result};
use serde_json::{json, Value};

use super::super::recheck::waiting_claims;
use super::acquire::{acquire, Acquired};
use super::check;
use super::failures::AttachFailureDto;
use super::report::{ClaimAttachProgressDto, PutBackOutcomeDto, SnapshotNoteDto};
use super::{
    attach, attach_to, attach_to_lesson, AttachDeps, AttachRequest, Evidence, LessonSourceRequest,
    Others,
};
use crate::dto::LearningSourceDto;
use crate::lessons::claim_reviews::dto::{AttachOutcomeDto, SourceAddedByDto};
use crate::lessons::content_verification::fits_window;
use crate::lessons::content_verification::tests::{fixture_completion, fixture_prompts};
use crate::reference_collection::ReferenceCollection;
use crate::source_library::LearningSourceLibraryRepository;
use crate::{repository::LearningRepository, tests};

const LESSON: &str = "lesson-1";
const WATER: &str = "Water boils at 100 °C at sea level.";
// The mercury claim shares no term with the water sources: under the subject
// rule a passage "mentions" a claim through any distinctive shared term, the
// unit "°C" included, and these tests need a source that is about another
// subject entirely.
const MERCURY: &str = "Mercury freezes at -38.83 degrees Celsius.";
const FIELD: &str =
    "Heat it. Water boils at 100 °C at sea level. Mercury freezes at -38.83 degrees Celsius.";
const NOTES: &str = "My boiling notes";
const PASTED: &str = "Measured in the kitchen at sea level: water boils at 100 °C, and the pot only gets hotter once it has boiled dry.";

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/attach_link_failures.json")).unwrap()
}

fn provenance(actor: Actor) -> EventProvenance {
    EventProvenance {
        actor,
        at: 1,
        job_id: None,
        app_version: "test".into(),
        checker_model: Some("fixture-judge".into()),
    }
}

/// A claim the machine checked once without support: Open, so evidence may
/// be attached.
fn open_claim(id: &str, statement: &str) -> ClaimLedgerEntry {
    let mut entry = ClaimLedgerEntry::extracted(
        ClaimId(id.into()),
        provenance(Actor::Machine),
        ClaimLocation::locate(0, UnitKind::Block, "body", statement, FIELD),
        statement.into(),
    )
    .unwrap();
    entry
        .append(
            provenance(Actor::Machine),
            ClaimEvent::Checked(Check {
                checker: Checker::Local {
                    model: "fixture-judge".into(),
                },
                result: CheckResult::Failed {
                    kind: VerdictKind::Unsupported,
                },
                reason: "No saved source states it.".into(),
                fingerprint: EvidenceFingerprint::of("strict", "fixture-judge", &[]),
                evidence: Vec::new(),
                window_tokens: 128_000,
            }),
        )
        .unwrap();
    entry
}

/// A claim the user took out of the lesson: closed.
fn removed_claim(id: &str, statement: &str) -> ClaimLedgerEntry {
    let mut entry = open_claim(id, statement);
    entry
        .append(
            provenance(Actor::User),
            ClaimEvent::UserAction {
                action: UserAction::Remove,
                note: None,
            },
        )
        .unwrap();
    entry
}

/// A claim the machine took out of the lesson, which a source may put back.
fn taken_out_claim(id: &str, statement: &str) -> ClaimLedgerEntry {
    let mut entry = open_claim(id, statement);
    entry
        .append(
            provenance(Actor::Machine),
            ClaimEvent::Superseded {
                successor: None,
                by: Actor::Machine,
            },
        )
        .unwrap();
    entry
}

/// A claim extracted and never checked: the pass that checks it owns it.
fn unchecked_claim(id: &str, statement: &str) -> ClaimLedgerEntry {
    ClaimLedgerEntry::extracted(
        ClaimId(id.into()),
        provenance(Actor::Machine),
        ClaimLocation::locate(0, UnitKind::Block, "body", statement, FIELD),
        statement.into(),
    )
    .unwrap()
}

/// The ledger port over memory, validating every event as the store does.
struct MemoryLedger {
    ledger: Mutex<Ledger>,
}

impl MemoryLedger {
    fn new(program_id: &str, claims: Vec<ClaimLedgerEntry>) -> Self {
        Self {
            ledger: Mutex::new(Ledger {
                lesson_id: LESSON.into(),
                review: Some(LessonReview {
                    program_id: program_id.into(),
                    job_id: "job-1".into(),
                    state:
                        lattice_core::domain::learning::claim_review::LessonReviewState::NeedsReview,
                    draft_sha256: "draft".into(),
                    checker_model: "fixture-judge".into(),
                    stop_reason: None,
                }),
                revision: Revision(7),
                claims,
            }),
        }
    }

    fn claim(&self, id: &str) -> ClaimLedgerEntry {
        let ledger = self.ledger.lock().unwrap();
        ledger
            .claims
            .iter()
            .find(|entry| entry.claim_id().0 == id)
            .cloned()
            .unwrap()
    }

    fn revision(&self) -> Revision {
        self.ledger.lock().unwrap().revision
    }
}

#[async_trait]
impl ClaimReviewStore for MemoryLedger {
    async fn load(&self, _lesson_id: &str) -> Result<Ledger> {
        Ok(self.ledger.lock().unwrap().clone())
    }

    async fn append(
        &self,
        _lesson_id: &str,
        claim_id: &ClaimId,
        provenance: EventProvenance,
        event: ClaimEvent,
        expected_revision: Revision,
    ) -> Result<Revision> {
        let mut ledger = self.ledger.lock().unwrap();
        if ledger.revision != expected_revision {
            return Err(AppError::InvalidState("stale revision".into()));
        }
        let entry = ledger
            .claims
            .iter_mut()
            .find(|entry| entry.claim_id() == claim_id)
            .ok_or_else(|| AppError::NotFound("claim".into()))?;
        entry.append(provenance, event)?;
        ledger.revision = Revision(ledger.revision.0 + 1);
        Ok(ledger.revision)
    }

    async fn set_lesson_review(&self, _lesson_id: &str, review: LessonReview) -> Result<Revision> {
        let mut ledger = self.ledger.lock().unwrap();
        ledger.review = Some(review);
        ledger.revision = Revision(ledger.revision.0 + 1);
        Ok(ledger.revision)
    }

    async fn hold_lesson_review(
        &self,
        _lesson_id: &str,
        stop_reason: Option<lattice_core::domain::learning::claim_review::StopReason>,
    ) -> Result<Option<Revision>> {
        let mut ledger = self.ledger.lock().unwrap();
        let Some(review) = ledger.review.as_mut() else {
            return Ok(None);
        };
        review.state = lattice_core::domain::learning::claim_review::LessonReviewState::NeedsReview;
        if stop_reason.is_some() {
            review.stop_reason = stop_reason;
        }
        ledger.revision = Revision(ledger.revision.0 + 1);
        Ok(Some(ledger.revision))
    }
}

/// The page or the error the web service answers with.
enum Reply {
    Page {
        url: String,
        title: String,
        content: String,
    },
    Error(fn(String) -> AppError, String),
    Status(u16, String),
}

struct ScriptedWeb {
    reply: Reply,
    fetched: Mutex<usize>,
}

impl ScriptedWeb {
    fn of(case: &Value) -> Self {
        let fetch = &case["fetch"];
        let reply = if let Some(page) = fetch.get("page") {
            Reply::Page {
                url: case["url"].as_str().unwrap().into(),
                title: page["title"].as_str().unwrap().into(),
                content: page["content"].as_str().unwrap().into(),
            }
        } else {
            let message: String = fetch["message"].as_str().unwrap().into();
            if fetch["error"] == "http_status" {
                let status = u16::try_from(fetch["status"].as_u64().unwrap()).unwrap();
                return Self {
                    reply: Reply::Status(status, message),
                    fetched: Mutex::new(0),
                };
            }
            let error: fn(String) -> AppError = match fetch["error"].as_str().unwrap() {
                "network" => AppError::Network,
                "invalid_input" => AppError::InvalidInput,
                "invalid_url" => AppError::InvalidUrl,
                "service_not_available" => AppError::ServiceNotAvailable,
                other => panic!("unknown fixture error {other}"),
            };
            Reply::Error(error, message)
        };
        Self {
            reply,
            fetched: Mutex::new(0),
        }
    }

    fn article() -> Self {
        let article = &fixture()["article"];
        Self::of(&json!({"url": article["url"], "fetch": {"page": article}}))
    }
}

#[async_trait]
impl WebServiceTrait for ScriptedWeb {
    async fn search_web(&self, _input: &WebSearchInput) -> Result<WebSearchOutput> {
        Err(AppError::ServiceNotAvailable(
            "no search in this fixture".into(),
        ))
    }
    async fn fetch_url_content(&self, url: &str) -> Result<FetchUrlContentOutput> {
        self.fetch_reference_content(url).await
    }
    async fn fetch_reference_content(&self, _url: &str) -> Result<FetchUrlContentOutput> {
        *self.fetched.lock().unwrap() += 1;
        match &self.reply {
            Reply::Page {
                url,
                title,
                content,
            } => Ok(FetchUrlContentOutput {
                url: url.clone(),
                title: Some(title.clone()),
                content: content.clone(),
                content_truncated: false,
                word_count: content.split_whitespace().count(),
                fetch_time_ms: 1.0,
                content_type: Some("text/html".into()),
                from_cache: false,
                read_via: Default::default(),
            }),
            Reply::Error(error, message) => Err(error(message.clone())),
            Reply::Status(status, message) => Err(AppError::HttpStatus {
                status: *status,
                message: message.clone(),
            }),
        }
    }
    fn validate_url(&self, _url: &str) -> Result<()> {
        Ok(())
    }
}

struct Snapshots {
    answer: ReferenceSnapshot,
    requested: Mutex<Vec<String>>,
}

impl Snapshots {
    fn answering(answer: ReferenceSnapshot) -> Self {
        Self {
            answer,
            requested: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl ReferenceSnapshotPort for Snapshots {
    async fn request(&self, url: &str, _retry: bool) -> Result<ReferenceSnapshot> {
        self.requested.lock().unwrap().push(url.into());
        Ok(self.answer.clone())
    }
    async fn status(&self, _url: &str) -> Result<Option<ReferenceSnapshot>> {
        Ok(None)
    }
}

/// A library holding no documents: every source is ranked by keyword.
struct EmptyLibrary;

#[async_trait]
impl LibraryPassagesPort for EmptyLibrary {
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

/// The claim judge, answering every check with `verdict` and finding no
/// objection when it reviews an approval.
struct Judge {
    verdict: &'static str,
    checks: Mutex<usize>,
}

impl Judge {
    fn says(verdict: &'static str) -> Self {
        Self {
            verdict,
            checks: Mutex::new(0),
        }
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for Judge {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let replies = fixture_prompts(request)
            .into_iter()
            .map(|_| {
                *self.checks.lock().unwrap() += 1;
                format!(
                    "{}\nReason: The fixture compared the passage.\nSource passage: passage-0",
                    self.verdict
                )
            })
            .collect();
        Ok(fixture_completion(request, replies))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Judge {
    fn model_name(&self) -> &str {
        "fixture-judge"
    }

    fn max_context_tokens(&self) -> usize {
        128_000
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Judge {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for Judge {}

impl lattice_core::application::ports::PromptCacheControl for Judge {}

struct World {
    db: lattice_core::shared::persistence::Database,
    pool: sqlx::SqlitePool,
    program_id: String,
    ledger: MemoryLedger,
}

async fn world() -> World {
    world_with(vec![
        open_claim("water", WATER),
        open_claim("mercury", MERCURY),
    ])
    .await
}

async fn world_with(claims: Vec<ClaimLedgerEntry>) -> World {
    let pool = tests::pool().await.unwrap();
    let db = lattice_core::shared::persistence::Database::new(pool.clone());
    let repo = LearningRepository::new(db.clone());
    let program = tests::fixture();
    repo.create(&program).await.unwrap();
    repo.accept(&crate::dto::AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await
    .unwrap();
    let program_id = program.summary.id.clone();
    let ledger = MemoryLedger::new(&program_id, claims);
    World {
        db,
        pool,
        program_id,
        ledger,
    }
}

impl World {
    async fn attach(
        &self,
        web: &dyn WebServiceTrait,
        snapshots: &dyn ReferenceSnapshotPort,
        judge: &dyn LLMPort,
        claim: &str,
        evidence: Evidence,
    ) -> Result<super::report::ClaimAttachReportDto> {
        let library = EmptyLibrary;
        attach(
            &AttachDeps {
                database: &self.db,
                store: &self.ledger,
                web,
                snapshots,
                documents: &library,
                courses: None,
                llm: judge,
                job_id: None,
            },
            AttachRequest {
                program_id: &self.program_id,
                lesson_id: LESSON,
                claim_id: &ClaimId(claim.into()),
                expected_revision: self.ledger.revision(),
                evidence,
            },
        )
        .await
    }

    /// An attach checked for `others` only, with the stages it reported.
    async fn attach_scoped(
        &self,
        judge: &dyn LLMPort,
        claim: &str,
        evidence: Evidence,
        others: &[ClaimId],
    ) -> (
        super::report::ClaimAttachReportDto,
        Vec<ClaimAttachProgressDto>,
    ) {
        let library = EmptyLibrary;
        let web = ScriptedWeb::article();
        let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
        let stages = Mutex::new(Vec::new());
        let progress = |stage: ClaimAttachProgressDto| stages.lock().unwrap().push(stage);
        let report = attach_to(
            &AttachDeps {
                database: &self.db,
                store: &self.ledger,
                web: &web,
                snapshots: &snapshots,
                documents: &library,
                courses: None,
                llm: judge,
                job_id: None,
            },
            AttachRequest {
                program_id: &self.program_id,
                lesson_id: LESSON,
                claim_id: &ClaimId(claim.into()),
                expected_revision: self.ledger.revision(),
                evidence,
            },
            Others::Only(others),
            &progress,
        )
        .await
        .unwrap();
        (report, stages.into_inner().unwrap())
    }

    /// A source added to the lesson as a whole, with the stages it reported.
    async fn attach_lesson(
        &self,
        web: &dyn WebServiceTrait,
        judge: &dyn LLMPort,
        expected_revision: Revision,
        evidence: Evidence,
    ) -> (
        Result<super::report::ClaimAttachReportDto>,
        Vec<ClaimAttachProgressDto>,
    ) {
        let library = EmptyLibrary;
        let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
        let stages = Mutex::new(Vec::new());
        let progress = |stage: ClaimAttachProgressDto| stages.lock().unwrap().push(stage);
        let report = attach_to_lesson(
            &AttachDeps {
                database: &self.db,
                store: &self.ledger,
                web,
                snapshots: &snapshots,
                documents: &library,
                courses: None,
                llm: judge,
                job_id: None,
            },
            LessonSourceRequest {
                program_id: &self.program_id,
                lesson_id: LESSON,
                expected_revision,
                evidence,
            },
            &progress,
        )
        .await;
        (report, stages.into_inner().unwrap())
    }

    fn event_counts(&self, ids: &[&str]) -> Vec<usize> {
        ids.iter()
            .map(|id| self.ledger.claim(id).events().len())
            .collect()
    }

    async fn source_count(&self) -> usize {
        LearningSourceLibraryRepository::new(self.db.clone())
            .workspace(&self.program_id)
            .await
            .unwrap()
            .sources
            .len()
    }

    fn pasted(title: &str) -> Evidence {
        Evidence::Text {
            title: title.into(),
            text: PASTED.into(),
        }
    }
}

#[tokio::test]
async fn link_failures_give_the_cards_message_and_save_nothing() {
    let world = world().await;
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("supported");
    let before = world.source_count().await;
    for case in fixture()["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let web = ScriptedWeb::of(case);
        let report = world
            .attach(
                &web,
                &snapshots,
                &judge,
                "water",
                Evidence::Link {
                    url: case["url"].as_str().unwrap().into(),
                },
            )
            .await
            .unwrap();
        let failure: AttachFailureDto = serde_json::from_value(case["expect"].clone()).unwrap();
        assert_eq!(report.failure.as_ref(), Some(&failure), "{name}");
        assert_eq!(report.lines, vec![failure.message.clone()], "{name}");
        assert!(
            report.source.is_none() && report.outcome.is_none(),
            "{name}"
        );
        assert_eq!(report.revision, 7, "{name}: nothing is recorded");
    }
    assert_eq!(world.source_count().await, before);
    assert_eq!(world.ledger.revision(), Revision(7));
    assert_eq!(*judge.checks.lock().unwrap(), 0);
    assert!(snapshots.requested.lock().unwrap().is_empty());
}

#[test]
fn an_article_with_a_subscribe_footer_is_not_a_wall() {
    let article = &fixture()["article"];
    let page = FetchUrlContentOutput {
        url: article["url"].as_str().unwrap().into(),
        title: Some(article["title"].as_str().unwrap().into()),
        content: article["content"].as_str().unwrap().into(),
        content_truncated: false,
        word_count: 0,
        fetch_time_ms: 0.0,
        content_type: None,
        from_cache: false,
        read_via: Default::default(),
    };
    assert!(AttachFailureDto::from_wall(&page.url, &page).is_none());
}

#[tokio::test]
async fn pasted_text_that_supports_the_claim_verifies_it_and_checks_the_others() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("supported");
    let report = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();

    assert_eq!(report.lines[0], format!("Verified against {NOTES}."));
    assert!(matches!(
        report.outcome,
        Some(AttachOutcomeDto::Checked { .. })
    ));
    let source = report.source.clone().unwrap();
    assert!(matches!(source.added_by, SourceAddedByDto::User));
    assert!(!report.already_saved);
    assert_eq!(report.snapshot, SnapshotNoteDto::NotApplicable);
    // The mercury claim has no passage in a text about boiling water.
    assert_eq!(report.others.tried, 1);
    assert_eq!(report.others.no_passage, 1);
    assert_eq!(
        report.lines[1],
        "Also checked 1 other open statement against this source: 0 verified, 1 no passage."
    );
    assert_eq!(report.revision, world.ledger.revision().0);

    let water = world.ledger.claim("water");
    let last = water.events().last().unwrap();
    assert_eq!(last.provenance.actor, Actor::User);
    let ClaimEvent::EvidenceAttached {
        source_version_id,
        result: AttachOutcome::Checked(check),
        ..
    } = &last.event
    else {
        panic!("expected EvidenceAttached, got {:?}", last.event);
    };
    assert_eq!(source_version_id, &source.source_version_id);
    assert!(matches!(check.result, CheckResult::Supported { .. }));
    assert!(check
        .evidence
        .iter()
        .all(|seen| seen.source_version_id == source.source_version_id));
    assert!(matches!(
        water.state(),
        ClaimState::ResolvedByEvidence { .. }
    ));
    // Nothing was recorded on a claim the source has no passage for.
    assert_eq!(world.ledger.claim("mercury").events().len(), 2);
    assert_eq!(*web.fetched.lock().unwrap(), 0);

    let saved = LearningSourceLibraryRepository::new(world.db.clone())
        .saved_version(&world.program_id, &source.source_version_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.added_by, SourceAddedBy::User);
}

#[tokio::test]
async fn the_same_text_again_is_checked_against_the_saved_source() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("unsupported");
    let first = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();
    let count = world.source_count().await;
    let second = world
        .attach(
            &web,
            &snapshots,
            &judge,
            "water",
            World::pasted("Another title"),
        )
        .await
        .unwrap();

    assert!(second.already_saved);
    assert_eq!(
        second.lines[0],
        format!("Already in your references as {NOTES}; checking against it.")
    );
    assert_eq!(
        second.source.unwrap().source_version_id,
        first.source.unwrap().source_version_id
    );
    assert_eq!(world.source_count().await, count);
}

#[tokio::test]
async fn a_contradicting_source_keeps_the_claim_for_the_user_with_its_reason() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("contradicted");
    let report = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();

    assert!(report.lines[0].starts_with(&format!("{NOTES} says otherwise")));
    let water = world.ledger.claim("water");
    assert!(!water.state().is_resolved());
    assert!(matches!(
        water.state().verdict(),
        Some(VerdictKind::Contradicted)
    ));
}

#[tokio::test]
async fn a_source_that_supports_a_taken_out_sentence_it_cannot_put_back_reports_no_place() {
    let world = world_with(vec![taken_out_claim("water", WATER)]).await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("supported");
    let report = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();

    assert_eq!(report.put_back, Some(PutBackOutcomeDto::NoPlace));
    assert!(
        !report
            .lines
            .iter()
            .any(|line| line.starts_with("The source supports it")),
        "{:?}",
        report.lines
    );
}

#[tokio::test]
async fn a_source_that_does_not_support_a_taken_out_sentence_reports_it_stays_out() {
    let world = world_with(vec![taken_out_claim("water", WATER)]).await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("contradicted");
    let report = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();

    assert_eq!(report.put_back, Some(PutBackOutcomeDto::StaysOut));
    assert!(
        !report
            .lines
            .iter()
            .any(|line| line.starts_with("The source does not support it")),
        "{:?}",
        report.lines
    );
}

#[tokio::test]
async fn a_claim_the_machine_did_not_take_out_has_no_put_back_outcome() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("supported");
    let report = world
        .attach(&web, &snapshots, &judge, "water", World::pasted(NOTES))
        .await
        .unwrap();

    assert_eq!(report.put_back, None);
}

#[tokio::test]
async fn a_link_is_saved_as_the_users_and_frozen() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Ready {
        sha256: "frozen-sha".into(),
    });
    let judge = Judge::says("supported");
    let url = fixture()["article"]["url"].as_str().unwrap().to_owned();
    let report = world
        .attach(
            &web,
            &snapshots,
            &judge,
            "water",
            Evidence::Link { url: url.clone() },
        )
        .await
        .unwrap();

    assert_eq!(report.snapshot, SnapshotNoteDto::Ready);
    assert_eq!(*snapshots.requested.lock().unwrap(), vec![url.clone()]);
    let source = report.source.unwrap();
    let saved = LearningSourceLibraryRepository::new(world.db.clone())
        .saved_version(&world.program_id, &source.source_version_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.snapshot_hash.as_deref(), Some("frozen-sha"));
    assert_eq!(saved.added_by, SourceAddedBy::User);

    // The same address again is not fetched again.
    let again = world
        .attach(&web, &snapshots, &judge, "mercury", Evidence::Link { url })
        .await
        .unwrap();
    assert!(again.already_saved);
    assert_eq!(*web.fetched.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_failed_frozen_copy_keeps_the_text_and_says_so() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Failed {
        reason: "the page blocked the capture".into(),
    });
    let judge = Judge::says("supported");
    let report = world
        .attach(
            &web,
            &snapshots,
            &judge,
            "water",
            Evidence::Link {
                url: fixture()["article"]["url"].as_str().unwrap().into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        report.lines.last().unwrap(),
        "Frozen copy not captured: the page blocked the capture; the text was saved."
    );
    assert!(report.source.is_some());
}

#[tokio::test]
async fn a_stale_review_is_refused_before_anything_is_saved() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let judge = Judge::says("supported");
    let before = world.source_count().await;
    let library = EmptyLibrary;
    let refused = attach(
        &AttachDeps {
            database: &world.db,
            store: &world.ledger,
            web: &web,
            snapshots: &snapshots,
            documents: &library,
            courses: None,
            llm: &judge,
            job_id: None,
        },
        AttachRequest {
            program_id: &world.program_id,
            lesson_id: LESSON,
            claim_id: &ClaimId("water".into()),
            expected_revision: Revision(3),
            evidence: World::pasted(NOTES),
        },
    )
    .await;
    assert!(matches!(refused, Err(AppError::InvalidState(_))));
    assert_eq!(world.source_count().await, before);
}

#[tokio::test]
async fn a_claim_scope_checks_that_claim_alone_and_reports_each_stage() {
    let world = world().await;
    let judge = Judge::says("supported");
    let (report, stages) = world
        .attach_scoped(&judge, "water", World::pasted(NOTES), &[])
        .await;

    assert_eq!(report.others.tried, 0);
    assert_eq!(world.ledger.claim("mercury").events().len(), 2);
    let names: Vec<Value> = stages
        .iter()
        .map(|stage| serde_json::to_value(stage).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            json!({ "stage": "saving" }),
            json!({ "stage": "checking", "done": 0, "total": 1, "statement": WATER }),
            json!({ "stage": "done" }),
        ]
    );
}

#[tokio::test]
async fn a_claims_scope_checks_the_chosen_claims_with_a_running_count() {
    let world = world().await;
    let judge = Judge::says("supported");
    let (report, stages) = world
        .attach_scoped(
            &judge,
            "water",
            World::pasted(NOTES),
            &[ClaimId("water".into()), ClaimId("mercury".into())],
        )
        .await;

    // The mercury claim is in scope; the pasted text has no passage for it.
    assert_eq!(report.others.tried, 1);
    assert_eq!(report.others.no_passage, 1);
    let checking: Vec<(u32, u32)> = stages
        .iter()
        .filter_map(|stage| match stage {
            ClaimAttachProgressDto::Checking { done, total, .. } => Some((*done, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(checking, [(0, 2), (1, 2)]);
    assert!(matches!(stages.last(), Some(ClaimAttachProgressDto::Done)));
}

#[tokio::test]
async fn a_new_source_is_checked_for_the_waiting_claims_by_the_machine() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let snapshots = Snapshots::answering(ReferenceSnapshot::Pending);
    let library = EmptyLibrary;
    let judge = Judge::says("supported");
    let deps = AttachDeps {
        database: &world.db,
        store: &world.ledger,
        web: &web,
        snapshots: &snapshots,
        documents: &library,
        courses: None,
        llm: &judge,
        job_id: None,
    };
    // Saved on the Sources tab: in the library, attached to no claim.
    let Acquired::Saved(source) = acquire(&deps, &world.program_id, &World::pasted(NOTES))
        .await
        .unwrap()
    else {
        panic!("the pasted text was not saved");
    };
    let version_id = source.saved.version_id;
    let lessons = [world.ledger.load(LESSON).await.unwrap()];
    let stages = Mutex::new(Vec::new());
    let progress = |stage: ClaimAttachProgressDto| stages.lock().unwrap().push(stage);

    let recheck = waiting_claims(&deps, &world.program_id, &version_id, &lessons, &progress)
        .await
        .unwrap();

    // Both claims wait; the boiling notes have a passage for water only.
    assert_eq!(recheck.lessons, 1);
    assert_eq!(recheck.tried, 2);
    assert_eq!(recheck.verified, 1);
    assert_eq!(recheck.not_verified, 0);
    assert_eq!(recheck.no_passage, 1);
    assert!(recheck.stopped.is_none());
    // The check is the machine's, outside any job, against the new source.
    let water = world.ledger.claim("water");
    let last = water.events().last().unwrap();
    assert_eq!(last.provenance.actor, Actor::Machine);
    assert!(last.provenance.job_id.is_none());
    let ClaimEvent::Checked(check) = &last.event else {
        panic!("expected Checked, got {:?}", last.event);
    };
    assert!(matches!(check.result, CheckResult::Supported { .. }));
    assert!(check
        .evidence
        .iter()
        .all(|seen| seen.source_version_id == version_id));
    assert_eq!(world.ledger.claim("mercury").events().len(), 2);
    let stages = stages.into_inner().unwrap();
    let checking: Vec<(u32, u32)> = stages
        .iter()
        .filter_map(|stage| match stage {
            ClaimAttachProgressDto::Checking { done, total, .. } => Some((*done, *total)),
            _ => None,
        })
        .collect();
    assert_eq!(checking, [(0, 2), (1, 2)]);
    assert!(matches!(stages.last(), Some(ClaimAttachProgressDto::Done)));
}

#[tokio::test]
async fn a_source_added_to_the_lesson_is_saved_and_every_open_claim_is_checked() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let judge = Judge::says("supported");
    let before = world.source_count().await;

    let (report, _) = world
        .attach_lesson(&web, &judge, world.ledger.revision(), World::pasted(NOTES))
        .await;
    let report = report.unwrap();

    assert_eq!(world.source_count().await, before + 1);
    assert!(report.failure.is_none());
    assert!(report.outcome.is_none());
    assert_eq!(report.source.as_ref().unwrap().title, NOTES);
    // Both open claims are tried, the water claim among them: none is excluded.
    assert_eq!(report.others.tried, 2);
    assert_eq!(report.others.verified, 1);
    assert_eq!(report.others.not_verified, 0);
    assert_eq!(report.others.no_passage, 1);
    assert!(report.others.stopped.is_none());
    let water = world.ledger.claim("water");
    let last = water.events().last().unwrap();
    assert_eq!(last.provenance.actor, Actor::Machine);
    let ClaimEvent::Checked(check) = &last.event else {
        panic!("expected Checked, got {:?}", last.event);
    };
    assert!(matches!(check.result, CheckResult::Supported { .. }));
    assert_eq!(world.ledger.claim("mercury").events().len(), 2);
    assert_eq!(report.revision, 8);
    assert_eq!(world.ledger.revision(), Revision(8));
}

#[tokio::test]
async fn a_source_added_to_the_lesson_leaves_closed_claims_alone() {
    let world = world_with(vec![
        open_claim("water", WATER),
        removed_claim("removed", WATER),
        unchecked_claim("unchecked", WATER),
        open_claim("mercury", MERCURY),
    ])
    .await;
    let web = ScriptedWeb::article();
    let judge = Judge::says("supported");
    let ids = ["water", "removed", "unchecked", "mercury"];
    let before = world.event_counts(&ids);

    let (report, _) = world
        .attach_lesson(&web, &judge, world.ledger.revision(), World::pasted(NOTES))
        .await;
    let report = report.unwrap();

    assert_eq!(report.others.tried, 2);
    assert_eq!(report.others.verified, 1);
    assert_eq!(report.others.no_passage, 1);
    let after = world.event_counts(&ids);
    assert_eq!(after[0], before[0] + 1);
    assert_eq!(after[1..], before[1..]);
}

#[tokio::test]
async fn adding_a_source_to_the_lesson_reports_each_stage_and_the_claim_total() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let judge = Judge::says("supported");

    let (report, stages) = world
        .attach_lesson(&web, &judge, world.ledger.revision(), World::pasted(NOTES))
        .await;
    report.unwrap();

    let names: Vec<Value> = stages
        .iter()
        .map(|stage| serde_json::to_value(stage).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            json!({ "stage": "saving" }),
            json!({ "stage": "checking", "done": 0, "total": 2, "statement": WATER }),
            json!({ "stage": "checking", "done": 1, "total": 2, "statement": MERCURY }),
            json!({ "stage": "done" }),
        ]
    );
}

#[tokio::test]
async fn a_stale_review_is_refused_before_a_lesson_source_is_saved() {
    let world = world().await;
    let web = ScriptedWeb::article();
    let judge = Judge::says("supported");
    let before = world.source_count().await;

    let (refused, stages) = world
        .attach_lesson(&web, &judge, Revision(3), World::pasted(NOTES))
        .await;

    let Err(AppError::InvalidState(text)) = refused else {
        panic!("expected a stale-review refusal");
    };
    assert_eq!(
        text,
        "The lesson's review changed; reload it and try again."
    );
    assert_eq!(world.source_count().await, before);
    assert_eq!(world.ledger.revision(), Revision(7));
    assert_eq!(*judge.checks.lock().unwrap(), 0);
    assert!(matches!(stages.last(), Some(ClaimAttachProgressDto::Done)));
}

#[tokio::test]
async fn a_lesson_source_that_cannot_be_saved_returns_the_failure_and_checks_nothing() {
    let world = world().await;
    let judge = Judge::says("supported");
    let before = world.source_count().await;
    let cases = fixture();
    let case = &cases["cases"][0];
    let web = ScriptedWeb::of(case);

    let (report, stages) = world
        .attach_lesson(
            &web,
            &judge,
            world.ledger.revision(),
            Evidence::Link {
                url: case["url"].as_str().unwrap().into(),
            },
        )
        .await;
    let report = report.unwrap();

    let failure: AttachFailureDto = serde_json::from_value(case["expect"].clone()).unwrap();
    assert_eq!(report.failure.as_ref(), Some(&failure));
    assert_eq!(report.lines, vec![failure.message.clone()]);
    assert!(report.source.is_none() && report.outcome.is_none());
    assert_eq!(report.others.tried, 0);
    assert_eq!(report.revision, 7);
    assert_eq!(world.source_count().await, before);
    assert_eq!(world.ledger.revision(), Revision(7));
    assert_eq!(*judge.checks.lock().unwrap(), 0);
    assert!(stages
        .iter()
        .all(|stage| !matches!(stage, ClaimAttachProgressDto::Checking { .. })));
    assert!(matches!(stages.last(), Some(ClaimAttachProgressDto::Done)));
}

#[tokio::test]
async fn a_lesson_with_no_open_claims_saves_the_source_and_checks_nothing() {
    let world = world_with(vec![
        removed_claim("removed", WATER),
        unchecked_claim("unchecked", MERCURY),
    ])
    .await;
    let web = ScriptedWeb::article();
    let judge = Judge::says("supported");
    let before = world.source_count().await;

    let (report, stages) = world
        .attach_lesson(&web, &judge, world.ledger.revision(), World::pasted(NOTES))
        .await;
    let report = report.unwrap();

    assert_eq!(world.source_count().await, before + 1);
    assert!(report.source.is_some() && report.failure.is_none());
    assert_eq!(report.others.tried, 0);
    assert_eq!(report.revision, 7);
    assert_eq!(*judge.checks.lock().unwrap(), 0);
    assert_eq!(
        report.lines.last().unwrap(),
        "No open statements in this lesson to check against it."
    );
    assert!(stages
        .iter()
        .all(|stage| !matches!(stage, ClaimAttachProgressDto::Checking { .. })));
    assert!(matches!(stages.last(), Some(ClaimAttachProgressDto::Done)));
}

/// A model with a chosen context window and no replies.
struct Window(usize);

#[async_trait]
impl lattice_core::application::ports::CompletionPort for Window {
    async fn complete(&self, _: &CompletionRequest) -> Result<CompletionResponse> {
        Err(AppError::InvalidState("This model answers nothing.".into()))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Window {
    fn model_name(&self) -> &str {
        "window-fixture"
    }

    fn max_context_tokens(&self) -> usize {
        self.0
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Window {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for Window {}

impl lattice_core::application::ports::PromptCacheControl for Window {}

#[tokio::test]
async fn an_attached_sources_passages_fill_the_single_claim_judges_window() {
    let filler = "The quick lemon fox jumps over the lazy dog. ".repeat(150);
    let sources = [LearningSourceDto {
        id: "source-1".into(),
        title: "Notes".into(),
        url: None,
        excerpt: format!("{WATER} {filler}{WATER} {filler}{WATER}"),
        acquired_at: 0,
    }];
    let references = ReferenceCollection::lexical(&sources).unwrap();
    let all = check::passages_from(&Window(1_000_000), &references, "source-1", WATER)
        .await
        .unwrap();
    assert!(all.len() >= 2);
    let window = (1..2_000_000)
        .find(|&window| fits_window(&Window(window), WATER, &all))
        .unwrap();

    let held = check::passages_from(&Window(window), &references, "source-1", WATER)
        .await
        .unwrap();

    assert_eq!(held.len(), all.len());
}

#[path = "write_tests.rs"]
mod write;
