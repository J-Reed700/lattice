//! A course's deep dives travel with it, as what was saved and nothing the course's rules derive.
use super::{export_copy, id, move_request, packs, preview_request, repack};
use crate::{
    dto::{
        AcceptLearningProgramRequestDto, LearningBlockDto, LearningBlockKind, LearningDeepDiveDto,
        LearningSectionDeepDiveDto,
    },
    lessons::ready_lesson::deepening::section_sha256,
    pack::{
        decode_learning_pack,
        sections::{DEEP_DIVES_ENTRY, PROGRAM_ENTRY},
    },
    portability_dto::LearningPackConflictPolicy,
    repository::{LearningRepository, NewDeepDive},
    tests::{fixture, pool, prepared},
};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;

const BILL: &str = "A bill passes both chambers and then takes the executive's signature.";
const VETO: &str = "A veto can be overridden by a two-thirds vote of both chambers.";

/// A course whose explaining section carries a deep dive that cites the
/// course's source, beside a recap that cannot take one. The section holds
/// two sentences, and the course's claim ledger leaves the second unverified.
/// Returns the course's id and the source's id.
async fn deepened_course(db: &Database) -> Result<(String, String)> {
    let repo = LearningRepository::new(db.clone());
    let program = fixture();
    repo.create(&program).await?;
    repo.accept(&AcceptLearningProgramRequestDto {
        program_id: program.summary.id.clone(),
        expected_revision: 0,
        title: program.summary.title.clone(),
    })
    .await?;
    let accepted = repo.get(&program.summary.id).await?;
    let lesson_id = accepted.modules[0].lessons[0].id.clone();
    let body = format!("{BILL} {VETO}");
    let mut lesson = prepared(&lesson_id);
    lesson.blocks = vec![
        LearningBlockDto::new(
            LearningBlockKind::Explanation,
            "How a bill becomes law".into(),
            body.clone(),
            vec![],
            vec![],
        ),
        LearningBlockDto::new(
            LearningBlockKind::Recap,
            "Takeaways".into(),
            "- Two chambers, then a signature.".into(),
            vec![],
            vec![],
        ),
    ];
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
    leave_unverified(db, &program.summary.id, &lesson_id, &body, VETO).await?;
    let source_id = program.sources[0].id.clone();
    repo.save_block_deep_dive(&NewDeepDive {
        program_id: &program.summary.id,
        lesson_id: &lesson_id,
        section_index: 0,
        section_sha256: &section_sha256("How a bill becomes law", BILL),
        content: "### Reconciling the chambers\n\nA conference committee settles differences.",
        source_ids: std::slice::from_ref(&source_id),
    })
    .await?;
    Ok((program.summary.id, source_id))
}

/// The course's review holds `sentence` of the first section, whose text is `body`, as unverified.
async fn leave_unverified(
    db: &Database,
    program_id: &str,
    lesson_id: &str,
    body: &str,
    sentence: &str,
) -> Result<()> {
    use crate::lessons::claim_reviews::repository::append_for_test_in;
    use lattice_core::domain::learning::claim_review::{
        Actor, ClaimEvent, ClaimId, ClaimLocation, EventProvenance, UnitKind, UnverifiedReason,
    };
    let job_id = id();
    let requested = serde_json::json!({
        "programId": program_id,
        "requestJson": serde_json::json!({ "lessonIds": [lesson_id] }).to_string(),
    });
    let mut tx = db.begin_write().await?;
    sqlx::query("INSERT INTO jobs(id,kind,subject_id,operation_id,payload_hash,status,requested_json,progress_current,progress_total,progress_message,staged_result_json,result_ref,created_at,finished_at) VALUES(?,'learning.lesson_preparation',?,?,'payload','completed',?,1,1,'Done','{\"lesson\":\"staged\"}',?,1,2)")
        .bind(&job_id)
        .bind(program_id)
        .bind(id())
        .bind(requested.to_string())
        .bind(format!("needs_review:{lesson_id}"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO learning_jobs(job_id,program_id,base_revision_number,content_revision) VALUES(?,?,1,7)")
        .bind(&job_id)
        .bind(program_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO learning_lesson_reviews(lesson_id,program_id,job_id,state,revision,draft_sha256,checker_model,opened_at,updated_at) VALUES(?,?,?,'ready',2,'draft-sha','checker',1,2)")
        .bind(lesson_id)
        .bind(program_id)
        .bind(&job_id)
        .execute(&mut *tx)
        .await?;
    let claim = ClaimId(uuid::Uuid::new_v4().to_string());
    let provenance = EventProvenance {
        actor: Actor::Machine,
        at: 1,
        job_id: None,
        app_version: "test".into(),
        checker_model: None,
    };
    let extracted = ClaimEvent::Extracted {
        location: ClaimLocation::locate(0, UnitKind::Block, "body", sentence, body),
        statement: sentence.into(),
    };
    let published = ClaimEvent::PublishedUnverified {
        reason: UnverifiedReason::Unsupported,
    };
    for event in [extracted, published] {
        append_for_test_in(&mut tx, lesson_id, &claim, provenance.clone(), event).await?;
    }
    tx.commit().await?;
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_round_trips_with_its_lesson_and_its_sources() -> Result<()> {
    let pool = pool().await?;
    let db = Database::new(pool);
    let (program_id, source_id) = deepened_course(&db).await?;
    let repo = LearningRepository::new(db.clone());
    let dir = tempfile::tempdir().expect("temp dir");
    let (copy_id, _) = export_copy(&packs(&db, dir.path()), &program_id).await?;
    let copy = repo.get(&copy_id).await?;
    let copied = &copy.modules[0].lessons[0];
    let [LearningSectionDeepDiveDto {
        section_index: 0,
        deep_dive: LearningDeepDiveDto {
            content,
            source_ids,
        },
    }] = copied.deep_dives.as_slice()
    else {
        panic!(
            "the deep dive came with the lesson, though its section holds a sentence the lesson never verified: {:?}",
            copied.deep_dives
        );
    };
    assert!(content.contains("conference committee"));
    let [copied_source] = source_ids.as_slice() else {
        panic!("one cited source: {source_ids:?}");
    };
    assert!(
        copy.sources
            .iter()
            .any(|source| &source.id == copied_source),
        "the cited source is one of the copy's own"
    );
    assert_ne!(copied_source, &source_id, "a copy has its own source ids");
    assert_eq!(
        copied.deepenable,
        [0],
        "what can take one is the copy's own rule"
    );
    Ok(())
}

/// What importing the pack of a deepened course is told after `change` edits
/// its first lesson's JSON and its deep dives, as the exporter would never
/// write them. Gives the refusal, or `None` when the pack is accepted.
async fn import_error_after(
    change: impl FnOnce(&mut serde_json::Value, &mut Vec<serde_json::Value>, &str),
) -> Result<Option<String>> {
    let pool = pool().await?;
    let db = Database::new(pool);
    let (program_id, source_id) = deepened_course(&db).await?;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = packs(&db, dir.path());
    let path = home.export(&move_request(&program_id)).await?.exports[0]
        .destination_path
        .clone();
    let decoded = decode_learning_pack(&std::fs::read(&path)?)?;
    let bytes = repack(&decoded, |input| {
        let mut program: serde_json::Value = {
            let entry = input
                .entries
                .iter()
                .find(|e| e.path == PROGRAM_ENTRY)
                .expect("the program entry");
            serde_json::from_slice(&entry.bytes).expect("JSON")
        };
        let mut dives: Vec<serde_json::Value> = {
            let entry = input
                .entries
                .iter()
                .find(|e| e.path == DEEP_DIVES_ENTRY)
                .expect("the deep dives entry");
            serde_json::from_slice(&entry.bytes).expect("JSON")
        };
        change(
            &mut program["modules"][0]["lessons"][0],
            &mut dives,
            &source_id,
        );
        for entry in &mut input.entries {
            if entry.path == PROGRAM_ENTRY {
                entry.bytes = serde_json::to_vec(&program).expect("JSON");
            }
            if entry.path == DEEP_DIVES_ENTRY {
                entry.bytes = serde_json::to_vec(&dives).expect("JSON");
            }
        }
    })?;
    let changed = dir.path().join("changed.lattice-learning");
    std::fs::write(&changed, bytes)?;
    let imported = home
        .preview(&preview_request(
            changed.to_str().expect("UTF-8 path"),
            LearningPackConflictPolicy::CreateCopy,
        ))
        .await;
    Ok(imported.err().map(|refused| refused.to_string()))
}

fn deep_dive_json(
    lesson_id: &serde_json::Value,
    section_index: u32,
    source_ids: &[&str],
) -> serde_json::Value {
    serde_json::json!({
        "lessonId": lesson_id,
        "sectionIndex": section_index,
        "deepDive": {
            "content": "### Reconciling the chambers\n\nA conference committee settles differences.",
            "sourceIds": source_ids,
        },
    })
}

#[tokio::test]
async fn a_deep_dive_on_a_section_that_cannot_take_one_is_refused() -> Result<()> {
    for (section_index, why) in [(1, "a recap"), (9, "past the last section")] {
        let refused = import_error_after(|lesson, dives, _| {
            dives.push(deep_dive_json(&lesson["id"], section_index, &[]));
            dives.remove(0);
        })
        .await?
        .expect("the pack is refused");
        assert!(refused.contains("cannot take one"), "{why}: {refused}");
    }
    let unprepared = import_error_after(|lesson, _, _| {
        lesson["preparation"] = serde_json::json!("outline");
    })
    .await?
    .expect("the pack is refused");
    assert!(
        unprepared.contains("cannot take one"),
        "a lesson not yet prepared: {unprepared}"
    );
    let twice = import_error_after(|lesson, dives, _| {
        dives.push(deep_dive_json(&lesson["id"], 0, &[]));
    })
    .await?
    .expect("the pack is refused");
    assert!(twice.contains("duplicate deep dive sections"), "{twice}");
    let nowhere = import_error_after(|_, dives, _| {
        dives.push(deep_dive_json(&serde_json::json!("no-such-lesson"), 0, &[]));
    })
    .await?
    .expect("the pack is refused");
    assert!(nowhere.contains("a lesson the pack lacks"), "{nowhere}");
    Ok(())
}

#[tokio::test]
async fn a_deep_dive_that_cites_a_source_the_pack_lacks_is_refused() -> Result<()> {
    let refused = import_error_after(|lesson, dives, source_id| {
        dives[0] = deep_dive_json(&lesson["id"], 0, &[source_id, "not-in-this-pack"]);
    })
    .await?
    .expect("the pack is refused");
    assert!(refused.contains("unknown source"), "{refused}");
    Ok(())
}

#[tokio::test]
async fn a_pack_with_no_deep_dives_imports_whatever_the_rule_for_them_now_says() -> Result<()> {
    let imported = import_error_after(|lesson, dives, _| {
        dives.clear();
        // What an exporter that listed the sections able to take one wrote, and what this one never reads.
        lesson["deepenable"] = serde_json::json!([1, 9]);
        lesson["preparation"] = serde_json::json!("outline");
    })
    .await?;
    assert_eq!(imported, None);
    Ok(())
}

#[tokio::test]
async fn a_pack_without_its_deep_dives_entry_is_refused() -> Result<()> {
    let pool = pool().await?;
    let db = Database::new(pool);
    let (program_id, _) = deepened_course(&db).await?;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = packs(&db, dir.path());
    let path = home.export(&move_request(&program_id)).await?.exports[0]
        .destination_path
        .clone();
    let decoded = decode_learning_pack(&std::fs::read(&path)?)?;
    let bytes = repack(&decoded, |input| {
        input.entries.retain(|entry| entry.path != DEEP_DIVES_ENTRY);
    })?;
    let without = dir.path().join("without.lattice-learning");
    std::fs::write(&without, bytes)?;

    let refused = home
        .preview(&preview_request(
            without.to_str().expect("UTF-8 path"),
            LearningPackConflictPolicy::CreateCopy,
        ))
        .await
        .expect_err("the pack is refused");

    assert!(
        refused.to_string().contains("missing its deep dives"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn a_pack_never_carries_which_sections_can_take_a_deep_dive() -> Result<()> {
    let pool = pool().await?;
    let db = Database::new(pool);
    let (program_id, _) = deepened_course(&db).await?;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = packs(&db, dir.path());
    let path = home.export(&move_request(&program_id)).await?.exports[0]
        .destination_path
        .clone();
    let decoded = decode_learning_pack(&std::fs::read(&path)?)?;
    let program: serde_json::Value = serde_json::from_slice(&decoded.entries[PROGRAM_ENTRY])?;
    let lesson = &program["modules"][0]["lessons"][0];
    assert_eq!(lesson["deepenable"], serde_json::json!([]));
    assert_eq!(
        lesson["deepDives"],
        serde_json::json!([]),
        "they have an entry of their own"
    );
    let saved: Vec<serde_json::Value> = serde_json::from_slice(&decoded.entries[DEEP_DIVES_ENTRY])?;
    assert_eq!(saved.len(), 1);
    Ok(())
}
