//! A published lesson's quiz bank stage (section 5.4), run by its quiz job,
//! and the lesson's own reviewed questions as bank items.
use super::*;
use crate::bank_writing::bank_steps;

fn seed_difficulty(kind: &LessonQuestionKind) -> u8 {
    match kind {
        LessonQuestionKind::Practice => 2,
        LessonQuestionKind::Quiz => 3,
        LessonQuestionKind::Test => 4,
    }
}

/// A lesson question with its key as the single-choice item it is in the bank
/// and in review. Options and their reasons keep the writer's order.
pub(crate) fn lesson_question_item(
    q: &LessonQuestion,
    key: &LessonAnswerKey,
    outcome_ids: Vec<String>,
) -> engine::LearningAssessmentCandidate {
    engine::LearningAssessmentCandidate {
        id: q.id.clone(),
        outcome_ids,
        format: LearningItemFormat::SingleChoice,
        difficulty: seed_difficulty(&q.kind),
        prompt: q.prompt.clone(),
        options: q.options.clone(),
        left: vec![],
        source_version_ids: q
            .source_ids
            .iter()
            .filter(|id| uuid::Uuid::parse_str(id).is_ok())
            .cloned()
            .collect(),
        rubric: vec![],
        key: engine::LearningAssessmentKey::Choice(key.correct_index),
        explanation: key.explanation.clone(),
        distractor_rationales: key
            .rationales
            .iter()
            .enumerate()
            .map(|(index, reason)| {
                if index == key.correct_index {
                    String::new()
                } else {
                    reason.clone()
                }
            })
            .collect(),
    }
}

/// A prepared lesson's own reviewed questions as bank items (single choice;
/// difficulty from their kind: practice 2, quiz 3, test 4). Options and their
/// reasons keep the writer's order, which claims and the published editor
/// address them by; every form draw shuffles them. A question that fails the
/// bank's checks stays, marked `dropped`, so the lesson's questions keep their
/// places.
#[cfg(test)]
pub(crate) fn lesson_seed_items(
    lesson_id: &str,
    outcome_id: &str,
    questions: &[LessonQuestion],
    keys: &[LessonAnswerKey],
) -> Vec<BankItem> {
    lesson_seed_items_with_unverified(
        lesson_id,
        outcome_id,
        questions,
        keys,
        &std::collections::HashSet::new(),
    )
}

/// [`lesson_seed_items`] for a prepared lesson: any question whose unit
/// carries an unverified/`no_source` claim is stored in place as `disputed`
/// instead of `agreed`, keeping it out of quiz banks until verified or fixed.
pub(crate) fn lesson_seed_items_verified(
    lesson_id: &str,
    outcome_id: &str,
    prepared: &crate::dto::PreparedLearningLesson,
) -> Vec<BankItem> {
    let unverified =
        prepared
            .verification
            .as_ref()
            .map_or_else(std::collections::HashSet::new, |report| {
                crate::content_verification::UnverifiedPolicy::from_report(report)
                    .unverified_question_indices(prepared.blocks.len())
            });
    lesson_seed_items_with_unverified(
        lesson_id,
        outcome_id,
        &prepared.questions,
        &prepared.keys,
        &unverified,
    )
}

fn lesson_seed_items_with_unverified(
    lesson_id: &str,
    outcome_id: &str,
    questions: &[LessonQuestion],
    keys: &[LessonAnswerKey],
    unverified_indices: &std::collections::HashSet<usize>,
) -> Vec<BankItem> {
    questions
        .iter()
        .enumerate()
        .filter_map(|(index, q)| {
            let key = keys.iter().find(|k| k.question_id == q.id)?;
            let candidate = lesson_question_item(q, key, vec![outcome_id.to_string()]);
            let review_status = match engine::validate_candidate(&candidate) {
                Ok(()) => match engine::checks::option_position_fault(&candidate, "") {
                    Some(fault) => {
                        tracing::info!(question = %q.id, "A lesson question naming option letters, numbers, or positions was kept out of the quiz bank's draws");
                        trace_lesson_seed(lesson_id, &q.prompt, &fault);
                        crate::assessment_repository::CandidateReviewStatus::Dropped
                    }
                    None if unverified_indices.contains(&index) => {
                        tracing::info!(question = %q.id, "An unverified lesson question was kept out of the quiz bank's draws");
                        trace_lesson_seed(
                            lesson_id,
                            &q.prompt,
                            "Question relies on unverified or no-source claims.",
                        );
                        crate::assessment_repository::CandidateReviewStatus::Disputed
                    }
                    None => crate::assessment_repository::CandidateReviewStatus::Agreed,
                },
                Err(error) => {
                    tracing::info!(question = %q.id, %error, "A lesson question was kept out of the quiz bank's draws");
                    trace_lesson_seed(lesson_id, &q.prompt, &error.to_string());
                    crate::assessment_repository::CandidateReviewStatus::Dropped
                }
            };
            Some(BankItem {
                item: candidate.into(),
                source_quote: String::new(),
                lesson_id: Some(lesson_id.to_string()),
                origin: crate::assessment_repository::CandidateOrigin::Lesson.as_str(),
                review_status,
            })
        })
        .collect()
}

fn trace_lesson_seed(lesson_id: &str, prompt: &str, reason: &str) {
    crate::lessons::trace::lesson_span(lesson_id).in_scope(|| {
        crate::lessons::trace::decided(
            crate::lessons::trace::Stage::Quiz,
            &format!("question {prompt}"),
            "kept out of the bank's draws",
            reason,
        );
    });
}

/// What the bank stage wrote for one lesson; saved before it is inserted.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LessonBank {
    /// The outcome the items address.
    pub outcome_id: String,
    pub items: Vec<AuthoredItem>,
    /// Items the checks or the blinded key review left out, with why.
    #[serde(default)]
    pub dropped: Vec<String>,
    pub author_model: Option<String>,
    /// Revisions of the lesson and its sections when this bank was authored.
    #[serde(default)]
    pub marks: Vec<lattice_core::shared::edits::ReadMark>,
}

/// Inputs for writing a prepared lesson's quiz bank around its reviewed seed questions.
pub(crate) struct LessonBankRequest<'a> {
    pub program_id: &'a str,
    pub lesson_id: &'a str,
    pub title: &'a str,
    pub objective: &'a str,
    pub material: Vec<MaterialPassage>,
    pub seeds: Vec<StoredItem>,
}

/// Write the rest of a published lesson's quiz bank from its blocks
/// (`material`), around its own reviewed questions (`seeds`).
pub(crate) async fn lesson_bank_stage(
    llm: &dyn LLMPort,
    database: &Database,
    request: LessonBankRequest<'_>,
) -> Result<LessonBank> {
    let LessonBankRequest {
        program_id,
        lesson_id,
        title,
        objective,
        material,
        seeds,
    } = request;
    let (outcome_id, settings, quiz_formats, companies) = {
        let mut tx = database.begin_read().await?;
        let existing =
            quiz_blueprints::repository::lesson_outcome_in(&mut tx, program_id, lesson_id).await?;
        let settings = quiz_blueprints::settings_in(&mut tx, program_id).await?;
        let quiz_formats =
            quiz_blueprints::lesson_quiz_formats_in(&mut tx, program_id, lesson_id).await?;
        let companies =
            crate::assessment_repository::program_companies_on(&mut tx, program_id).await?;
        tx.commit().await?;
        (
            existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            settings,
            quiz_formats,
            companies,
        )
    };
    let facts = CourseFacts {
        program_title: String::new(),
        modules: vec![],
        lessons: vec![LessonFacts {
            id: lesson_id.into(),
            module_id: String::new(),
            title: title.into(),
            objective: objective.into(),
            prepared: true,
            outcome_id: Some(outcome_id.clone()),
            source_version_ids: vec![],
            quiz_formats,
        }],
    };
    let scope = LearningQuizScopeDto {
        kind: LearningQuizScopeKind::Lesson,
        id: Some(lesson_id.into()),
    };
    let Some(blueprint) = quiz_blueprints::blueprint_for(&scope, &facts, &settings) else {
        return Ok(LessonBank {
            outcome_id,
            ..LessonBank::default()
        });
    };
    let requirements: Vec<engine::LearningBlueprintRequirement> = blueprint
        .slots
        .iter()
        .map(|slot| slot.requirement.clone())
        .collect();
    let seed_items: Vec<engine::LearningAssessmentCandidate> =
        seeds.iter().cloned().map(Into::into).collect();
    let seed_keys: Vec<crate::assessment::item_review::RepeatKey> = seed_items
        .iter()
        .map(crate::assessment::item_review::RepeatKey::of)
        .collect();
    let seed_prompts: Vec<String> = seed_keys
        .iter()
        .map(crate::assessment::item_review::RepeatKey::describe)
        .collect();
    let held: Vec<usize> = requirements
        .iter()
        .map(|requirement| {
            seed_items
                .iter()
                .filter(|seed| engine::eligible_for(seed, requirement))
                .count()
        })
        .collect();
    let needs: Vec<AuthoringNeed> = bank_steps(&requirements, &held)
        .into_iter()
        .filter_map(|(index, count, pass)| {
            Some(AuthoringNeed {
                requirement: requirements.get(index)?.clone(),
                outcome_title: title.into(),
                outcome_description: objective.into(),
                lesson_id: Some(lesson_id.into()),
                count,
                pass,
                material: material.clone(),
                existing_prompts: seed_prompts.clone(),
            })
        })
        .collect();
    let mut written: Vec<AuthoredItem> = Vec::new();
    let mut dropped: Vec<String> = Vec::new();
    let mut held_keys_map = std::collections::HashMap::new();
    held_keys_map.insert(outcome_id.clone(), seed_keys);
    let mut writing = BankWriting::with_held(needs, held_keys_map);
    while let Some(need) = writing.next() {
        let held_keys = writing.held_keys_for(&need);
        let authored =
            generation::author_items_with_keys(llm, &need, &held_keys, &companies).await?;
        writing.wrote(&need, &authored);
        written.extend(authored.items);
        dropped.extend(authored.dropped);
    }
    Ok(LessonBank {
        outcome_id,
        items: written,
        dropped,
        author_model: Some(llm.model_name().to_string()),
        marks: Vec::new(),
    })
}
