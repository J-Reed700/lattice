//! Deck saves, card edits, listing and deletion in the Study repository.
use super::{study_dto::*, study_repository::StudyRepository};
use crate::tests::pool;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use sqlx::SqlitePool;

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

async fn fk_pool() -> Result<SqlitePool> {
    let pool = pool().await?;
    sqlx::query("PRAGMA foreign_keys=ON").execute(&pool).await?;
    Ok(pool)
}

fn source() -> StudySourceDto {
    let excerpt = "Pesto Genovese is made from basil, pine nuts, garlic and cheese.";
    StudySourceDto {
        chunk_id: "chunk-4".into(),
        document_id: id(),
        file_name: "italian-cooking.pdf".into(),
        file_path: "/library/italian-cooking.pdf".into(),
        excerpt: excerpt.into(),
        url: None,
        citation_id: 1,
        support: lattice_core::application::contracts::replies::SupportDto::cites([excerpt]),
    }
}

fn card(
    deck_id: &str,
    format: StudyCardFormat,
    options: &[&str],
    correct_index: usize,
    due_at: i64,
) -> StudyCardDto {
    StudyCardDto {
        id: id(),
        format,
        deck_id: deck_id.into(),
        question: "Which herb is the base of pesto Genovese?".into(),
        answer: "Basil".into(),
        options: options.iter().map(|o| (*o).to_owned()).collect(),
        correct_index,
        explanation: "The passage lists basil first.".into(),
        source: source(),
        citations: vec![],
        topic: "Sauces".into(),
        due_at,
        interval_days: 0,
        review_count: 0,
        lapses: 0,
        suspended: false,
    }
}

fn deck(created_at: i64, cards: impl FnOnce(&str) -> Vec<StudyCardDto>) -> StudyDeckDto {
    let id = id();
    StudyDeckDto {
        cards: cards(&id),
        id,
        title: "Italian sauces".into(),
        focus: "pesto".into(),
        study_goal: "Cook regional sauces".into(),
        model_name: "fixture-model".into(),
        created_at,
        target_at: None,
    }
}

#[track_caller]
fn assert_invalid<T: std::fmt::Debug>(result: Result<T>) {
    assert!(
        matches!(result, Err(AppError::InvalidInput(_))),
        "expected InvalidInput, got {result:?}"
    );
}

#[tokio::test]
async fn a_deck_with_one_malformed_card_is_not_saved_at_all() -> Result<()> {
    let pool = fk_pool().await?;
    let database = Database::new(pool.clone());
    let repo = StudyRepository::new(database.clone());
    let mc = StudyCardFormat::MultipleChoice;
    let qa = StudyCardFormat::QuestionAnswer;

    let out_of_range = deck(1_000, |d| {
        vec![
            card(d, mc, &["Basil", "Mint"], 0, 0),
            card(d, mc, &["Basil", "Mint"], 2, 0),
        ]
    });
    assert_invalid(repo.save(&out_of_range).await);
    assert!(matches!(
        repo.get(&out_of_range.id).await,
        Err(AppError::NotFound(_))
    ));
    let orphan_cards: i64 = sqlx::query_scalar("SELECT count(*) FROM study_cards WHERE deck_id=?")
        .bind(&out_of_range.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(orphan_cards, 0);

    assert_invalid(
        repo.save(&deck(1_000, |d| vec![card(d, mc, &[], 0, 0)]))
            .await,
    );
    assert_invalid(
        repo.save(&deck(1_000, |d| vec![card(d, qa, &["Basil"], 0, 0)]))
            .await,
    );
    assert!(repo.list(0).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn decks_list_newest_first_with_due_counts_and_round_trip_citations() -> Result<()> {
    let pool = fk_pool().await?;
    let database = Database::new(pool.clone());
    let repo = StudyRepository::new(database.clone());
    let mc = StudyCardFormat::MultipleChoice;
    let older = deck(1_000, |d| {
        vec![card(d, mc, &["Basil", "Mint", "Sage"], 0, 500)]
    });
    let newer = deck(2_000, |d| {
        vec![
            card(d, StudyCardFormat::QuestionAnswer, &[], 0, 100),
            card(d, mc, &["Basil", "Parsley"], 0, 9_000),
        ]
    });
    repo.save(&older).await?;
    repo.save(&newer).await?;

    let listed = repo.list(1_000).await?;
    assert_eq!(
        listed.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        vec![newer.id.as_str(), older.id.as_str()]
    );
    assert_eq!((listed[0].card_count, listed[0].due_count), (2, 1));
    assert_eq!((listed[1].card_count, listed[1].due_count), (1, 1));
    assert_eq!(listed[0].quiz_attempts, 0);
    assert_eq!(repo.list(10_000).await?[0].due_count, 2);

    let stored = repo.get(&newer.id).await?;
    assert_eq!(stored.cards.len(), 2);
    assert_eq!(
        stored.cards[0].id, newer.cards[0].id,
        "cards keep insertion order"
    );
    assert_eq!(stored.cards[0].format, StudyCardFormat::QuestionAnswer);
    assert_eq!(
        stored.cards[0].citations.len(),
        1,
        "the primary source becomes the citation"
    );
    assert_eq!(stored.cards[0].source.chunk_id, "chunk-4");
    assert_eq!(stored.study_goal, "Cook regional sauces");

    repo.delete_deck(&newer.id).await?;
    repo.delete_deck(&newer.id).await?;
    let cards: i64 = sqlx::query_scalar("SELECT count(*) FROM study_cards WHERE deck_id=?")
        .bind(&newer.id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(cards, 0, "deleting a deck removes its cards");
    assert_eq!(repo.list(0).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn editing_keeps_choices_distinct_and_edits_free_answers_in_place() -> Result<()> {
    let pool = fk_pool().await?;
    let database = Database::new(pool.clone());
    let repo = StudyRepository::new(database.clone());
    let saved = deck(1_000, |d| {
        vec![
            card(
                d,
                StudyCardFormat::MultipleChoice,
                &["Basil", "Mint", "Sage"],
                0,
                0,
            ),
            card(d, StudyCardFormat::QuestionAnswer, &[], 0, 0),
        ]
    });
    repo.save(&saved).await?;
    let (choice_id, free_id) = (saved.cards[0].id.clone(), saved.cards[1].id.clone());
    let edits = crate::edits::content_edits(&database)?;
    let apply_edit = |card_id: String, answer_path: &'static str, answer: String| {
        let edits = edits.clone();
        async move {
            use lattice_core::shared::edits::{ContentEditRequest, EditOp, EditSource};
            let content = crate::edits::keys::card_ref(&card_id);
            let opened = edits.open(&content).await?;
            edits
                .apply(&ContentEditRequest {
                    edit_id: id(),
                    content,
                    expected_revision: opened.revision,
                    ops: vec![
                        EditOp::Replace {
                            path: "/question".into(),
                            value: serde_json::json!("Which herb gives pesto its colour?"),
                        },
                        EditOp::Replace {
                            path: answer_path.into(),
                            value: serde_json::json!(answer),
                        },
                        EditOp::Replace {
                            path: "/explanation".into(),
                            value: serde_json::json!("Basil leaves are bright green."),
                        },
                    ],
                    source: EditSource::Learner,
                    target: None,
                })
                .await
        }
    };

    assert_invalid(apply_edit(choice_id.clone(), "/choices/0/text", "  mint ".into()).await);
    // Re-entering the current correct answer in a new case is not a clash.
    apply_edit(choice_id.clone(), "/choices/0/text", "BASIL".into()).await?;
    apply_edit(choice_id.clone(), "/choices/0/text", "Sweet basil".into()).await?;
    apply_edit(free_id.clone(), "/answer", "Fresh basil".into()).await?;
    let missing = edits.open(&crate::edits::keys::card_ref(&id())).await;
    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");

    let stored = repo.get(&saved.id).await?;
    let choice = &stored.cards[0];
    assert_eq!(choice.options, vec!["Sweet basil", "Mint", "Sage"]);
    assert_eq!(choice.answer, "Sweet basil");
    assert_eq!(choice.question, "Which herb gives pesto its colour?");
    assert_eq!(choice.explanation, "Basil leaves are bright green.");
    let free = &stored.cards[1];
    assert_eq!(free.answer, "Fresh basil");
    assert!(free.options.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_target_pulls_late_cards_due_and_spaces_reviews_to_land_before_it() -> Result<()> {
    use super::schedule::{DAY_MS, FINAL_WINDOW_MS, RELEARN_STEP_MS};
    let pool = fk_pool().await?;
    let database = Database::new(pool.clone());
    let repo = StudyRepository::new(database.clone());
    let qa = StudyCardFormat::QuestionAnswer;
    let now = 1_000 * DAY_MS;
    let target = now + DAY_MS;
    let saved = deck(1_000, |d| {
        vec![
            card(d, qa, &[], 0, now + 3 * DAY_MS),
            card(d, qa, &[], 0, now + DAY_MS / 4),
        ]
    });
    repo.save(&saved).await?;

    repo.set_target(&saved.id, Some(target), now).await?;
    let loaded = repo.get(&saved.id).await?;
    assert_eq!(loaded.target_at, Some(target));
    assert_eq!(repo.list(now).await?[0].target_at, Some(target));
    let late = &loaded.cards[0];
    assert_eq!(late.due_at, now, "a card due after the target is due now");
    assert_eq!(
        loaded.cards[1].due_at,
        now + DAY_MS / 4,
        "an earlier one keeps its time"
    );
    assert!(target - FINAL_WINDOW_MS > now + DAY_MS / 4);

    let review = |rating, review_id: String, expected_reviews| ReviewStudyCardRequestDto {
        review_id,
        card_id: late.id.clone(),
        expected_reviews,
        selected_option: None,
        rating,
    };
    let missed = repo
        .review(&review(StudyRating::Again, id(), 0), now)
        .await?;
    assert_eq!(missed.due_at, now + RELEARN_STEP_MS);
    let recalled = repo
        .review(&review(StudyRating::Good, id(), 1), missed.due_at)
        .await?;
    assert!(recalled.due_at > missed.due_at && recalled.due_at < target);

    repo.set_target(&saved.id, None, now).await?;
    assert_eq!(repo.get(&saved.id).await?.target_at, None);
    repo.set_target(&saved.id, Some(target), now).await?;
    repo.delete_deck(&saved.id).await?;
    let orphans: i64 = sqlx::query_scalar("SELECT count(*) FROM study_deck_targets")
        .fetch_one(&pool)
        .await?;
    assert_eq!(orphans, 0, "deleting a deck deletes its target");
    assert!(matches!(
        repo.set_target(&saved.id, Some(target), now).await,
        Err(AppError::NotFound(_))
    ));
    Ok(())
}

#[tokio::test]
async fn stored_cards_require_persisted_citation_numbers_and_support() -> Result<()> {
    let pool = fk_pool().await?;
    let db = Database::new(pool.clone());
    let repo = StudyRepository::new(db);
    let saved = deck(10, |d| {
        vec![card(
            d,
            StudyCardFormat::MultipleChoice,
            &["Basil", "Mint"],
            0,
            10,
        )]
    });
    repo.save(&saved).await?;
    let legacy_json = serde_json::json!([
        {
            "chunkId": "c1",
            "documentId": "doc1",
            "fileName": "first.md",
            "filePath": "/first.md",
            "excerpt": "First source excerpt."
        }
    ])
    .to_string();
    sqlx::query("UPDATE study_cards SET source_json=? WHERE id=?")
        .bind(legacy_json)
        .bind(&saved.cards[0].id)
        .execute(&pool)
        .await?;

    assert!(repo.get(&saved.id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn stored_cards_preserve_non_cites_support_when_anchors_exist() -> Result<()> {
    use lattice_core::application::contracts::replies::{
        ByteSpanDto, QuoteDto, Relation, SupportDto,
    };

    let pool = fk_pool().await?;
    let db = Database::new(pool);
    let repo = StudyRepository::new(db);
    let mut saved = deck(10, |d| {
        vec![card(
            d,
            StudyCardFormat::MultipleChoice,
            &["Basil", "Mint"],
            0,
            10,
        )]
    });
    let quote = saved.cards[0].source.excerpt.clone();
    let span = ByteSpanDto {
        start: 0,
        end: quote.len(),
    };
    saved.cards[0].source.citation_id = 3;
    saved.cards[0].source.support = SupportDto {
        relation: Relation::Quotes,
        anchors: vec![QuoteDto {
            exact: quote.clone(),
            span: Some(span),
        }],
    };
    let mut second = source();
    second.citation_id = 7;
    second.support = SupportDto {
        relation: Relation::Backs,
        anchors: vec![QuoteDto {
            exact: quote.clone(),
            span: None,
        }],
    };
    saved.cards[0].citations = vec![saved.cards[0].source.clone(), second];
    repo.save(&saved).await?;

    let reloaded = repo.get(&saved.id).await?;
    let card = &reloaded.cards[0];
    assert_eq!(card.source.citation_id, 3);
    assert_eq!(card.source.support.relation, Relation::Quotes);
    assert_eq!(card.source.support.anchors[0].exact, quote);
    assert_eq!(card.source.support.anchors[0].span, Some(span));
    assert_eq!(card.citations[1].citation_id, 7);
    assert_eq!(card.citations[1].support.relation, Relation::Backs);
    Ok(())
}

#[tokio::test]
async fn create_blank_deck_and_add_cards_of_both_formats() -> Result<()> {
    use super::study_service;

    let pool = fk_pool().await?;
    let db = Database::new(pool);
    let repo = StudyRepository::new(db);

    let deck = study_service::create_deck(
        &repo,
        CreateStudyDeckRequestDto {
            title: "  Rust ownership  ".into(),
            focus: " borrowing ".into(),
            study_goal: " Interview prep ".into(),
        },
    )
    .await?;
    assert_eq!(deck.title, "Rust ownership");
    assert_eq!(deck.focus, "borrowing");
    assert_eq!(deck.study_goal, "Interview prep");
    assert_eq!(deck.model_name, "manual");
    assert!(deck.cards.is_empty());

    let qa = study_service::add_card(
        &repo,
        AddStudyCardRequestDto {
            deck_id: deck.id.clone(),
            format: StudyCardFormat::QuestionAnswer,
            question: "What does &mut T guarantee?".into(),
            answer: "Exclusive mutable access.".into(),
            options: vec![],
            correct_index: 0,
            explanation: "Aliasing XOR mutability.".into(),
            topic: "Borrow checker".into(),
        },
    )
    .await?;
    assert_eq!(qa.format, StudyCardFormat::QuestionAnswer);
    assert_eq!(qa.topic, "Borrow checker");
    assert!(!qa.suspended);

    let mc = study_service::add_card(
        &repo,
        AddStudyCardRequestDto {
            deck_id: deck.id.clone(),
            format: StudyCardFormat::MultipleChoice,
            question: "Which smart pointer allows shared ownership across threads?".into(),
            answer: String::new(),
            options: vec!["Rc".into(), "Arc".into(), "Box".into()],
            correct_index: 1,
            explanation: "Arc uses atomic reference counting.".into(),
            topic: "Concurrency".into(),
        },
    )
    .await?;
    assert_eq!(mc.format, StudyCardFormat::MultipleChoice);
    assert_eq!(mc.answer, "Arc");
    assert_eq!(mc.correct_index, 1);
    assert_eq!(mc.options, vec!["Rc", "Arc", "Box"]);

    let duplicate_err = study_service::add_card(
        &repo,
        AddStudyCardRequestDto {
            deck_id: deck.id.clone(),
            format: StudyCardFormat::MultipleChoice,
            question: "Duplicate options?".into(),
            answer: String::new(),
            options: vec!["Same".into(), "same".into()],
            correct_index: 0,
            explanation: String::new(),
            topic: String::new(),
        },
    )
    .await;
    assert!(matches!(duplicate_err, Err(AppError::InvalidInput(_))));

    let reloaded = repo.get(&deck.id).await?;
    assert_eq!(reloaded.cards.len(), 2);
    Ok(())
}

#[tokio::test]
async fn suspend_reset_format_switch_and_delete_card_lifecycle() -> Result<()> {
    use super::study_service;

    let pool = fk_pool().await?;
    let db = Database::new(pool.clone());
    let repo = StudyRepository::new(db);
    let saved = deck(10, |d| {
        vec![card(
            d,
            StudyCardFormat::QuestionAnswer,
            &[],
            0,
            10,
        )]
    });
    let card_id = saved.cards[0].id.clone();
    repo.save(&saved).await?;

    // Review once so schedule has non-zero progress.
    let reviewed = repo
        .review(
            &ReviewStudyCardRequestDto {
                review_id: id(),
                card_id: card_id.clone(),
                expected_reviews: 0,
                selected_option: None,
                rating: StudyRating::Again,
            },
            1_000,
        )
        .await?;
    assert_eq!(reviewed.review_count, 1);
    assert_eq!(reviewed.lapses, 1);

    // Switch Q&A -> MultipleChoice while preserving schedule.
    let switched = study_service::set_card_format(
        &repo,
        SetStudyCardFormatRequestDto {
            card_id: card_id.clone(),
            format: StudyCardFormat::MultipleChoice,
            answer: String::new(),
            options: vec!["Basil".into(), "Oregano".into(), "Thyme".into()],
            correct_index: 0,
        },
    )
    .await?;
    assert_eq!(switched.format, StudyCardFormat::MultipleChoice);
    assert_eq!(switched.answer, "Basil");
    assert_eq!(switched.review_count, 1);
    assert_eq!(switched.lapses, 1);

    // Pause card: excluded from due count, reflected in suspended_count, and refuses reviews.
    let paused = study_service::set_card_suspended(
        &repo,
        SetStudyCardSuspendedRequestDto {
            card_id: card_id.clone(),
            suspended: true,
        },
    )
    .await?;
    assert!(paused.suspended);
    let summary = repo.list(paused.due_at + 10_000).await?;
    assert_eq!(summary[0].due_count, 0);
    assert_eq!(summary[0].suspended_count, 1);
    let blocked = repo
        .review(
            &ReviewStudyCardRequestDto {
                review_id: id(),
                card_id: card_id.clone(),
                expected_reviews: 1,
                selected_option: Some(0),
                rating: StudyRating::Good,
            },
            paused.due_at + 10_000,
        )
        .await;
    assert!(matches!(blocked, Err(AppError::InvalidState(_))));

    // Resume card: back in due count with schedule intact.
    let resumed = study_service::set_card_suspended(
        &repo,
        SetStudyCardSuspendedRequestDto {
            card_id: card_id.clone(),
            suspended: false,
        },
    )
    .await?;
    assert!(!resumed.suspended);
    assert_eq!(resumed.review_count, 1);
    let summary = repo.list(resumed.due_at + 10_000).await?;
    assert_eq!(summary[0].due_count, 1);
    assert_eq!(summary[0].suspended_count, 0);

    // Reset progress: clears reviews and restores fresh schedule.
    let reset = repo.reset_card_progress(&card_id, 50_000).await?;
    assert_eq!(reset.review_count, 0);
    assert_eq!(reset.lapses, 0);
    assert_eq!(reset.interval_days, 0);
    assert_eq!(reset.due_at, 50_000);
    let review_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM study_reviews WHERE card_id=?")
        .bind(&card_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(review_rows, 0);

    // Delete single card: leaves deck intact and removes card.
    study_service::delete_card(&repo, &card_id).await?;
    let reloaded = repo.get(&saved.id).await?;
    assert!(reloaded.cards.is_empty());
    assert!(matches!(
        study_service::delete_card(&repo, &card_id).await,
        Err(AppError::NotFound(_))
    ));
    Ok(())
}
