//! The course the tests of deep dives and critiques read, and what holds across
//! them: the lesson they are given, and the deep dives saved beside it.

use crate::dto::*;
use crate::generation::CHECK_REVEAL;
use crate::lessons::ready_lesson::deepening::section_sha256;
use crate::lessons::ready_lesson::ReadyLesson;
use crate::repository::{LearningRepository, NewDeepDive};
use crate::tests::{fixture, pool, prepared};
use crate::tutor::{create_tutor_chat, CourseTurn, CreateTutorChatRequestDto};
use futures::future::BoxFuture;
use lattice_core::application::contracts::tools::FunctionCall;
use lattice_core::application::ports::llm_port::CompletionResponse;
use lattice_core::application::ports::turn_source::TurnSourcePort;
use lattice_core::application::services::model_contract::kept::{KeptNames, MemoryNames};
use lattice_core::domain::learning::claim_review::{
    Actor, Check, CheckResult, Checker, ClaimEvent, ClaimId, ClaimLocation, EventProvenance,
    EvidenceFingerprint, ReopenCause, UnitKind, UnverifiedReason,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;

pub(super) fn reply(text: String) -> BoxFuture<'static, Result<CompletionResponse>> {
    Box::pin(std::future::ready(Ok(CompletionResponse::from_text(text))))
}

pub(super) fn block(
    kind: LearningBlockKind,
    title: &str,
    body: &str,
    sources: &[String],
) -> LearningBlockDto {
    LearningBlockDto::new(kind, title.into(), body.into(), sources.to_vec(), vec![])
}

pub(super) fn check_body(question: &str, reveal: &str) -> String {
    format!("{question}\n\n{CHECK_REVEAL}\n\n{reveal}")
}

/// An accepted course with one ready lesson.
pub(super) struct Seeded {
    pub(super) db: Database,
    pool: SqlitePool,
    pub(super) program_id: String,
    pub(super) lesson_id: String,
    pub(super) source_ids: Vec<String>,
}

fn provenance(actor: Actor) -> EventProvenance {
    EventProvenance {
        actor,
        at: 1,
        job_id: None,
        app_version: "test".into(),
        checker_model: None,
    }
}

impl Seeded {
    pub(super) fn repo(&self) -> LearningRepository {
        LearningRepository::new(self.db.clone())
    }

    pub(super) async fn lesson(&self) -> Result<LearningLessonDto> {
        let program = self.repo().get(&self.program_id).await?;
        program
            .modules
            .into_iter()
            .flat_map(|module| module.lessons)
            .find(|lesson| lesson.id == self.lesson_id)
            .ok_or_else(|| AppError::NotFound("lesson".into()))
    }

    /// The lesson as a reader that works in it reads it.
    pub(super) async fn ready(&self) -> Result<ReadyLesson> {
        self.repo()
            .ready_lesson(&self.program_id, &self.lesson_id, "reading it")
            .await
    }

    pub(super) async fn content_revision(&self) -> Result<i64> {
        Ok(
            sqlx::query_scalar("SELECT content_revision FROM learning_programs WHERE id=?")
                .bind(&self.program_id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// The course's status becomes `status`, `draft` or `active`.
    pub(super) async fn set_status(&self, status: &str) -> Result<()> {
        sqlx::query("UPDATE learning_programs SET status=? WHERE id=?")
            .bind(status)
            .bind(&self.program_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Saves `content` as the deep dive of section `index`, written from the section as it now reads.
    pub(super) async fn save_deep_dive(&self, index: u32, content: &str) -> Result<()> {
        let ready = self.ready().await?;
        let section = ready.section(index)?;
        self.repo()
            .save_block_deep_dive(&NewDeepDive {
                program_id: &self.program_id,
                lesson_id: &self.lesson_id,
                section_index: index,
                section_sha256: &section_sha256(&section.block.title, &section.verified),
                content,
                source_ids: &[],
            })
            .await
    }

    /// The claim ledger, which a course's lessons are reviewed in.
    async fn open_review(&self) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "INSERT OR IGNORE INTO jobs (id, kind, subject_id, operation_id, payload_hash, status, requested_json, progress_current, progress_total, progress_message, created_at) \
             VALUES ('job', 'learning.lesson_preparation', ?, 'op', 'h', 'pending', '{}', 0, 1, 'Waiting', 1)",
        )
        .bind(&self.program_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) VALUES(?,?,'job','ready',1,'sha','m',1,1)",
        )
        .bind(&self.lesson_id)
        .bind(&self.program_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// A claim on `sentence` of section `ordinal`, whose text is `body`, and the `events` of its history after its extraction.
    pub(super) async fn claim(
        &self,
        ordinal: usize,
        body: &str,
        sentence: &str,
        events: Vec<ClaimEvent>,
    ) -> Result<ClaimId> {
        self.open_review().await?;
        let claim = ClaimId(uuid::Uuid::new_v4().to_string());
        let mut tx = self.db.begin_write().await?;
        let extracted = ClaimEvent::Extracted {
            location: ClaimLocation::locate(ordinal, UnitKind::Block, "body", sentence, body),
            statement: sentence.into(),
        };
        for event in std::iter::once(extracted).chain(events) {
            crate::lessons::claim_reviews::repository::append_for_test_in(
                &mut tx,
                &self.lesson_id,
                &claim,
                provenance(Actor::Machine),
                event,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(claim)
    }

    /// The claim ledger holds `sentence` of section `ordinal`, whose text is `body`, as unverified.
    pub(super) async fn leave_unverified(
        &self,
        ordinal: usize,
        body: &str,
        sentence: &str,
    ) -> Result<()> {
        let published = ClaimEvent::PublishedUnverified {
            reason: UnverifiedReason::Unsupported,
        };
        self.claim(ordinal, body, sentence, vec![published]).await?;
        Ok(())
    }

    /// The claim ledger holds `sentence` of section `ordinal`, whose text is `body`, as supported by `version`.
    pub(super) async fn support(
        &self,
        ordinal: usize,
        body: &str,
        sentence: &str,
        version: &str,
    ) -> Result<ClaimId> {
        let checked = ClaimEvent::Checked(Check {
            checker: Checker::Local {
                model: "scripted".into(),
            },
            result: CheckResult::Supported {
                source_version_id: version.into(),
                supporting_quote: sentence.into(),
            },
            reason: "Checked.".into(),
            fingerprint: EvidenceFingerprint::of("lesson-evidence-v21", "scripted", &[]),
            evidence: vec![],
            window_tokens: 32_768,
        });
        self.claim(ordinal, body, sentence, vec![checked]).await
    }

    /// What deleting the source of `version` does to the claim `claim`, which rested on it.
    pub(super) async fn reopen_for_deleted_source(
        &self,
        claim: &ClaimId,
        version: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        crate::lessons::claim_reviews::repository::append_for_test_in(
            &mut tx,
            &self.lesson_id,
            claim,
            provenance(Actor::Machine),
            ClaimEvent::Reopened {
                cause: ReopenCause::SourceDeleted(version.into()),
            },
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// An accepted course whose first lesson is ready with the blocks `blocks` writes, given the ids of
/// the course's sources, each of which is a `(title, text)`.
pub(super) async fn seed(
    lesson_title: &str,
    sources: &[(&str, &str)],
    blocks: impl FnOnce(&[String]) -> Vec<LearningBlockDto>,
) -> Result<Seeded> {
    let pool = pool().await?;
    let db = Database::new(pool.clone());
    let repo = LearningRepository::new(db.clone());
    let mut program = fixture();
    program.modules[0].lessons[0].title = lesson_title.into();
    program.sources = sources
        .iter()
        .map(|(title, text)| LearningSourceDto {
            id: uuid::Uuid::new_v4().to_string(),
            title: (*title).into(),
            url: None,
            excerpt: (*text).into(),
            acquired_at: 1,
        })
        .collect();
    let source_ids: Vec<String> = program.sources.iter().map(|s| s.id.clone()).collect();
    repo.create(&program).await?;
    repo.accept(&AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await?;
    let accepted = repo.get(&program.summary.id).await?;
    let lesson_id = accepted.modules[0].lessons[0].id.clone();
    let mut lesson = prepared(&lesson_id);
    lesson.blocks = blocks(&source_ids);
    lesson.verification = Some(crate::content_verification::tests::attest(
        &lesson_id, &lesson,
    ));
    repo.prepare(
        &program.summary.id,
        &lesson_id,
        accepted.summary.revision,
        &lesson,
    )
    .await?;
    Ok(Seeded {
        db,
        pool,
        program_id: program.summary.id,
        lesson_id,
        source_ids,
    })
}

pub(super) const DOUGH: &str = "Yeast ferments the sugars in dough and releases carbon dioxide, which the gluten network traps so the dough rises. Warmer dough ferments faster because yeast metabolism speeds up.";

/// A lesson on bread: an explanation citing the course's one source, a check, and a recap.
pub(super) async fn bread() -> Result<Seeded> {
    seed("Why bread dough rises", &[("A baking handbook", DOUGH)], |sources| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "Fermentation in dough",
                "Yeast turns sugar into carbon dioxide and alcohol. The gluten network traps the gas.",
                sources,
            ),
            block(
                LearningBlockKind::Check,
                "Check the proof",
                &check_body(
                    "Why does a cold kitchen slow the rise?",
                    "Yeast metabolism slows when the dough is cool, so less gas forms.",
                ),
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Gas trapped by gluten makes dough rise.",
                &[],
            ),
        ]
    })
    .await
}

/// The first sentence of the loaf's explanation, which the lesson verifies.
pub(super) const RISE: &str = "Yeast turns sugar into carbon dioxide and alcohol.";
/// Its second, which a test may leave unverified.
pub(super) const HYDRATION: &str = "Every loaf needs exactly seventy-two percent hydration.";

/// A lesson on a loaf whose explanation holds two sentences, one to leave unverified.
pub(super) async fn loaf() -> Result<Seeded> {
    seed("Hydration in a loaf", &[], |_| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "Hydration",
                &format!("{RISE} {HYDRATION}"),
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Hydration is a ratio.",
                &[],
            ),
        ]
    })
    .await
}

#[tokio::test]
async fn the_lesson_lists_the_sections_that_can_take_a_deep_dive_by_the_one_rule() -> Result<()> {
    let seeded = bread().await?;
    assert_eq!(
        seeded.lesson().await?.deepenable,
        [0],
        "the explaining section of a ready lesson in an accepted course"
    );

    seeded.set_status("draft").await?;
    assert!(
        seeded.lesson().await?.deepenable.is_empty(),
        "a course not yet accepted has none"
    );

    seeded.set_status("active").await?;
    let program = seeded.repo().get(&seeded.program_id).await?;
    let unprepared = &program.modules[0].lessons[1];
    assert!(
        unprepared.deepenable.is_empty(),
        "a lesson not yet prepared has none"
    );
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_is_only_saved_for_the_section_it_was_written_from() -> Result<()> {
    let seeded = bread().await?;
    let ready = seeded.ready().await?;
    let explaining = ready.section(0)?;
    let save = |index: u32, section_sha256: String| {
        let repo = seeded.repo();
        let (program_id, lesson_id) = (seeded.program_id.clone(), seeded.lesson_id.clone());
        async move {
            repo.save_block_deep_dive(&NewDeepDive {
                program_id: &program_id,
                lesson_id: &lesson_id,
                section_index: index,
                section_sha256: &section_sha256,
                content: "More.",
                source_ids: &[],
            })
            .await
        }
    };
    let changed = save(0, section_sha256("Fermentation in dough", "Another text."))
        .await
        .unwrap_err();
    assert!(matches!(changed, AppError::Conflict(_)), "{changed:?}");
    let check = ready.section(1)?;
    let not_explaining = save(1, section_sha256(&check.block.title, &check.verified))
        .await
        .unwrap_err();
    assert!(
        matches!(not_explaining, AppError::InvalidInput(_)),
        "{not_explaining:?}"
    );
    let missing = save(7, section_sha256("t", "b")).await.unwrap_err();
    assert!(matches!(missing, AppError::NotFound(_)), "{missing:?}");
    save(
        0,
        section_sha256(&explaining.block.title, &explaining.verified),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_is_not_saved_for_a_section_whose_verified_text_changed_while_it_was_written(
) -> Result<()> {
    let seeded = loaf().await?;
    let body = format!("{RISE} {HYDRATION}");
    let ready = seeded.ready().await?;
    let section = ready.section(0)?;
    let written_from = section_sha256(&section.block.title, &section.verified);

    seeded.leave_unverified(0, &body, HYDRATION).await?;

    let refused = seeded
        .repo()
        .save_block_deep_dive(&NewDeepDive {
            program_id: &seeded.program_id,
            lesson_id: &seeded.lesson_id,
            section_index: 0,
            section_sha256: &written_from,
            content: "Hydration is a ratio of water to flour.",
            source_ids: &[],
        })
        .await
        .unwrap_err();
    assert!(matches!(refused, AppError::Conflict(_)), "{refused:?}");
    assert!(seeded.lesson().await?.deep_dives.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_edit_that_leaves_a_sections_verified_text_keeps_its_deep_dive() -> Result<()> {
    let seeded = loaf().await?;
    let body = format!("{RISE} {HYDRATION}");
    seeded.leave_unverified(0, &body, HYDRATION).await?;
    seeded
        .save_deep_dive(
            0,
            "### Water and flour\n\nHydration is a ratio of the two weights.",
        )
        .await?;

    // The edit drops a sentence the lesson never verified, so what a reader sees is as it was.
    let mut tx = seeded.db.begin_write().await?;
    crate::lessons::claim_reviews::repository::blocks::write_section(
        &mut tx,
        &seeded.lesson_id,
        0,
        "Hydration",
        RISE,
    )
    .await?;
    tx.commit().await?;

    let saved = seeded.lesson().await?.deep_dives;
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0].section_index, 0);
    Ok(())
}

#[tokio::test]
async fn a_rewritten_section_loses_its_deep_dive() -> Result<()> {
    let seeded = bread().await?;
    seeded
        .save_deep_dive(
            0,
            "### Gas production\n\nYeast respiration slows as the dough cools.",
        )
        .await?;
    assert_eq!(seeded.lesson().await?.deep_dives.len(), 1);

    let mut tx = seeded.db.begin_write().await?;
    crate::lessons::claim_reviews::repository::blocks::write_section(
        &mut tx,
        &seeded.lesson_id,
        0,
        "Fermentation in dough",
        "Yeast turns sugar into carbon dioxide.",
    )
    .await?;
    tx.commit().await?;
    assert!(seeded.lesson().await?.deep_dives.is_empty());
    Ok(())
}

/// An undo puts a section back as it was: the deep dive written from it is
/// read again, since its section hashes to it once more.
#[tokio::test]
async fn a_section_put_back_as_it_was_reads_its_deep_dive_again() -> Result<()> {
    let seeded = bread().await?;
    seeded
        .save_deep_dive(
            0,
            "### Gas production\n\nYeast respiration slows as the dough cools.",
        )
        .await?;
    for body in [
        "Yeast turns sugar into carbon dioxide.",
        "Yeast turns sugar into carbon dioxide and alcohol. The gluten network traps the gas.",
    ] {
        let mut tx = seeded.db.begin_write().await?;
        crate::lessons::claim_reviews::repository::blocks::write_section(
            &mut tx,
            &seeded.lesson_id,
            0,
            "Fermentation in dough",
            body,
        )
        .await?;
        tx.commit().await?;
    }
    let read = seeded.lesson().await?.deep_dives;
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0].section_index, 0);
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_goes_out_of_use_when_the_claims_of_its_section_are_reopened() -> Result<()> {
    let seeded = loaf().await?;
    let body = format!("{RISE} {HYDRATION}");
    let claim = seeded.support(0, &body, HYDRATION, "version-1").await?;
    seeded
        .save_deep_dive(
            0,
            "### Water and flour\n\nHydration is a ratio of the two weights.",
        )
        .await?;
    assert_eq!(seeded.lesson().await?.deep_dives.len(), 1);

    seeded
        .reopen_for_deleted_source(&claim, "version-1")
        .await?;

    assert!(
        seeded.lesson().await?.deep_dives.is_empty(),
        "the sentence it was written from is no longer verified"
    );
    assert!(seeded.ready().await?.section(0)?.deep_dive.is_none());
    Ok(())
}

#[tokio::test]
async fn a_ready_lesson_holds_each_sections_verified_text_and_the_deep_dive_still_valid(
) -> Result<()> {
    let seeded = loaf().await?;
    let body = format!("{RISE} {HYDRATION}");
    seeded.leave_unverified(0, &body, HYDRATION).await?;
    seeded
        .save_deep_dive(0, "### Water and flour\n\nA ratio of weights.")
        .await?;

    let ready = seeded.ready().await?;
    assert_eq!(ready.sections().len(), 2);
    assert_eq!(
        ready.section(0)?.verified,
        RISE,
        "what is unverified is left out"
    );
    assert_eq!(ready.section(1)?.verified, "- Hydration is a ratio.");
    assert!(
        ready.section(0)?.deep_dive.is_some(),
        "a deep dive written from it"
    );
    assert!(ready.section(1)?.deep_dive.is_none());

    seeded.leave_unverified(0, &body, RISE).await?;
    let stale = seeded.ready().await?;
    assert!(
        stale.section(0)?.deep_dive.is_none(),
        "a deep dive written from text that has since changed is not read"
    );
    Ok(())
}

#[tokio::test]
async fn a_lesson_that_is_not_ready_is_not_read() -> Result<()> {
    let seeded = bread().await?;
    let program = seeded.repo().get(&seeded.program_id).await?;
    let outline = &program.modules[0].lessons[1];
    let refused = seeded
        .repo()
        .ready_lesson(&seeded.program_id, &outline.id, "reading it")
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Prepare the lesson before reading it"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn verified_sections_keep_code_and_leave_out_what_is_unverified() -> Result<()> {
    let body = "Hydration is the weight of water over the weight of flour.\n\n```\nhydration = water_g / flour_g\n```\n\nEvery sourdough needs exactly seventy-two percent hydration.";
    let seeded = seed("Dough hydration", &[], |_| {
        vec![
            block(LearningBlockKind::Explanation, "Hydration", body, &[]),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Hydration is a ratio.",
                &[],
            ),
        ]
    })
    .await?;
    let unsupported = "Every sourdough needs exactly seventy-two percent hydration.";
    seeded.leave_unverified(0, body, unsupported).await?;

    let ready = seeded.ready().await?;
    let kept: Vec<&str> = ready
        .sections()
        .iter()
        .map(|section| section.verified.as_str())
        .collect();
    assert!(
        kept[0].contains("hydration = water_g / flour_g"),
        "{kept:?}"
    );
    assert!(kept[0].contains("Hydration is the weight of water"));
    assert!(!kept[0].contains("seventy-two"));
    assert_eq!(kept[1], "- Hydration is a ratio.");
    Ok(())
}

#[tokio::test]
async fn the_tutor_reads_a_lessons_verified_text_and_valid_deep_dives_saved_beside_it() -> Result<()>
{
    let seeded = bread().await?;
    seeded
        .save_deep_dive(
            0,
            "### Heat and yeast\n\nA warm kitchen speeds the yeast and shortens the proof.",
        )
        .await?;
    let conversation = create_tutor_chat(
        &seeded.db,
        &CreateTutorChatRequestDto {
            program_id: seeded.program_id.clone(),
            lesson_id: None,
            title: "Tutor".into(),
        },
    )
    .await?;
    let names = KeptNames::new(std::sync::Arc::new(MemoryNames::new()));
    let turn = CourseTurn::resolve(
        &seeded.db,
        None,
        &conversation,
        std::sync::Arc::new(|| {}),
        names.open(&conversation).await?,
    )
    .await?
    .expect("the chat is bound to the course");

    let read = turn
        .execute_tool(
            FunctionCall::new(
                uuid::Uuid::new_v4().to_string(),
                "read_lesson",
                serde_json::json!({}),
            ),
            20_000,
        )
        .await?;

    let text = read
        .data
        .expect("a result")
        .as_str()
        .expect("text")
        .to_owned();
    assert!(
        text.contains("Yeast turns sugar into carbon dioxide"),
        "{text}"
    );
    assert!(
        text.contains("#### Under the hood")
            && text.contains("A warm kitchen speeds the yeast and shortens the proof."),
        "valid saved deep dives are visible to the tutor: {text}"
    );
    Ok(())
}
