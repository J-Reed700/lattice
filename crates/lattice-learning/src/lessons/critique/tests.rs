//! Critiquing a learner's answer: what it is judged against, what is refused, what the learner is shown.

use super::contract::LessonResponseCritique;
use super::critique_response;
use crate::dto::*;
use crate::lessons::depth_tests::{block, bread, check_body, reply, seed, Seeded};
use async_trait::async_trait;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::application::services::model_contract::shape::Schema;
use lattice_core::application::services::model_contract::test_support::{snapshot, ScriptedModel};
use lattice_core::shared::error::{AppError, Result};
use serde_json::json;
use std::sync::Mutex;

fn critique_reply(verdict: &str, follow_up: &str) -> String {
    json!({
        "verdict": verdict,
        "summary": "You named the main cause and left out how the others depend on it.",
        "strengths": [{"text": "Named the central cause"}],
        "gaps": [{"text": "Say how the other causes depend on it"}, {"text": "  "}],
        "followUpQuestion": follow_up,
    })
    .to_string()
}

fn on_critique(verdict: &'static str, follow_up: &'static str) -> ScriptedModel {
    ScriptedModel::new()
        .on_request::<LessonResponseCritique>(move |_, _| reply(critique_reply(verdict, follow_up)))
}

fn critique_request(
    seeded: &Seeded,
    response: LessonResponseDto,
) -> CritiqueLessonResponseRequestDto {
    CritiqueLessonResponseRequestDto {
        program_id: seeded.program_id.clone(),
        lesson_id: seeded.lesson_id.clone(),
        response,
    }
}

fn answer_check(section_index: u32, text: &str) -> LessonResponseDto {
    LessonResponseDto::Check {
        section_index,
        learner_response: text.into(),
    }
}

fn from_memory(text: &str) -> LessonResponseDto {
    LessonResponseDto::FromMemory {
        learner_response: text.into(),
    }
}

#[tokio::test]
async fn a_check_answer_is_judged_against_the_verified_question_and_reveal() -> Result<()> {
    let seeded = bread().await?;
    let model = on_critique("partial", "What does warmth change about the yeast?");
    let critique = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(1, "The yeast gets lazy.")),
    )
    .await?;
    assert_eq!(critique.verdict, LessonCritiqueVerdict::Partial);
    assert_eq!(critique.strengths, vec!["Named the central cause"]);
    assert_eq!(critique.gaps, vec!["Say how the other causes depend on it"]);
    assert_eq!(
        critique.follow_up_question.as_deref(),
        Some("What does warmth change about the yeast?")
    );
    let prompt = model.sent()[0].prompt();
    assert!(prompt.contains("Why does a cold kitchen slow the rise?"));
    assert!(prompt.contains("Yeast metabolism slows when the dough is cool"));
    assert!(prompt.contains("The yeast gets lazy."));
    Ok(())
}

#[tokio::test]
async fn no_follow_up_question_is_none() -> Result<()> {
    let seeded = bread().await?;
    let critique = critique_response(
        &seeded.db,
        &on_critique("solid", "  "),
        &critique_request(
            &seeded,
            from_memory("Gluten traps the gas that yeast makes."),
        ),
    )
    .await?;
    assert_eq!(critique.verdict, LessonCritiqueVerdict::Solid);
    assert_eq!(critique.follow_up_question, None);
    Ok(())
}

#[tokio::test]
async fn a_note_said_twice_is_reported_once() -> Result<()> {
    let seeded = bread().await?;
    let model = ScriptedModel::new().on_request::<LessonResponseCritique>(|_, _| {
        reply(
            json!({
                "verdict": "partial",
                "summary": "You named the cause and not what follows from it.",
                "strengths": [{"text": "Named the cause"}, {"text": " Named the cause "}],
                "gaps": [{"text": "Say what warmth changes"}, {"text": "Say what warmth changes"}],
                "followUpQuestion": "",
            })
            .to_string(),
        )
    });
    let critique = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(1, "The yeast gets lazy.")),
    )
    .await?;
    assert_eq!(critique.strengths, vec!["Named the cause"]);
    assert_eq!(critique.gaps, vec!["Say what warmth changes"]);
    Ok(())
}

#[tokio::test]
async fn a_check_without_a_verified_answer_is_refused_not_judged_against_the_raw_text() -> Result<()>
{
    let reveal = "Atropine blocks the vagus nerve and so raises a slow heart rate.";
    let body = check_body("What does atropine do to a slow heart rate?", reveal);
    let seeded = seed("Cardiac drugs", &[], |_| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "The vagus nerve",
                "The vagus nerve slows the heart.",
                &[],
            ),
            block(LearningBlockKind::Check, "Atropine", &body, &[]),
        ]
    })
    .await?;
    seeded.leave_unverified(1, &body, reveal).await?;
    let model = ScriptedModel::new();

    let refused = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(1, "It speeds it up.")),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&refused, AppError::InvalidInput(m) if m.contains("no verified question and answer")),
        "{refused:?}"
    );
    let not_a_check = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(0, "It slows it.")),
    )
    .await
    .unwrap_err();
    assert!(not_a_check.to_string().contains("Only check sections"));
    assert!(model.sent().is_empty());
    Ok(())
}

#[tokio::test]
async fn recall_from_memory_leaves_out_sections_without_verified_text_and_refuses_when_none_remain(
) -> Result<()> {
    let causes = "The assassination at Sarajevo set the alliances in motion.";
    let seeded = seed("Causes of the First World War", &[], |_| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "Alliances",
                "Two armed blocs bound their members to answer an attack on one.",
                &[],
            ),
            block(
                LearningBlockKind::WorkedExample,
                "The July crisis",
                causes,
                &[],
            ),
            block(
                LearningBlockKind::Recap,
                "Takeaways",
                "- Alliances turned a local crisis into a general war.",
                &[],
            ),
        ]
    })
    .await?;
    seeded.leave_unverified(1, causes, causes).await?;
    let model = on_critique("solid", "");
    critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, from_memory("Alliances widened the war.")),
    )
    .await?;
    let prompt = model.sent()[0].prompt();
    assert!(prompt.contains("Two armed blocs"));
    assert!(prompt.contains("Alliances turned a local crisis"));
    assert!(
        !prompt.contains("Sarajevo"),
        "an unverified section is left out"
    );

    let alone = seed("The July crisis", &[], |_| {
        vec![
            block(LearningBlockKind::Explanation, "Sarajevo", causes, &[]),
            block(LearningBlockKind::Recap, "Takeaways", "- A crisis.", &[]),
        ]
    })
    .await?;
    alone.leave_unverified(0, causes, causes).await?;
    let refused = critique_response(
        &alone.db,
        &ScriptedModel::new(),
        &critique_request(&alone, from_memory("A crisis.")),
    )
    .await
    .unwrap_err();
    assert!(
        refused.to_string().contains("no verified text"),
        "{refused}"
    );
    Ok(())
}

#[tokio::test]
async fn an_empty_answer_is_refused_and_a_long_answer_is_bounded_by_model_window() -> Result<()> {
    let seeded = bread().await?;
    let model = on_critique("solid", "  ");
    let empty = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, from_memory("  ")),
    )
    .await
    .unwrap_err();
    assert!(empty.to_string().contains("Write your answer first"));

    let long = "Gluten traps the gas that yeast makes. ".repeat(350);
    assert!(long.chars().count() > 12_000);
    let checked = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, from_memory(&long)),
    )
    .await?;
    assert_eq!(checked.verdict, LessonCritiqueVerdict::Solid);

    let tiny = on_critique("solid", "  ").window(2_048);
    let overflowed = critique_response(
        &seeded.db,
        &tiny,
        &critique_request(&seeded, from_memory(&long)),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(overflowed, AppError::WindowTooSmall(_)),
        "{overflowed:?}"
    );
    Ok(())
}

#[test]
fn the_critique_request_reads_the_camel_case_the_frontend_sends() {
    let read = |response: serde_json::Value| {
        serde_json::from_value::<CritiqueLessonResponseRequestDto>(
            json!({"programId": "p", "lessonId": "l", "response": response}),
        )
    };
    let check =
        read(json!({"kind": "check", "sectionIndex": 2, "learnerResponse": "Because."})).unwrap();
    assert!(matches!(
        check.response,
        LessonResponseDto::Check { section_index: 2, ref learner_response } if learner_response == "Because."
    ));
    let memory = read(json!({"kind": "from_memory", "learnerResponse": "It was."})).unwrap();
    assert_eq!(memory.response.learner_response(), "It was.");
    assert!(read(json!({"kind": "check", "learnerResponse": "No index."})).is_err());
    assert!(read(json!({"kind": "recite", "learnerResponse": "x"})).is_err());
}

#[tokio::test]
async fn prompt_snapshot_lesson_response_critique() -> Result<()> {
    let seeded = bread().await?;
    let model = on_critique("partial", "What does warmth change about the yeast?");
    critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(1, "The yeast gets lazy.")),
    )
    .await?;
    let requests: Vec<_> = model.sent().into_iter().map(|sent| sent.request).collect();
    snapshot::assert_requests(
        env!("CARGO_MANIFEST_DIR"),
        "lesson-response-critique",
        &requests,
    );
    Ok(())
}

#[test]
fn the_critique_instructions_describe_the_judgement_without_a_subject() {
    crate::tests::assert_subject_neutral(super::contract::SYSTEM);
}

/// What only the tide lesson's explanation holds.
const TIDE_MARK: &str = "spring tides come with the new and full moon";

/// A backend that counts exactly, a prompt holding the tide lesson's explanation at ten
/// times the estimate and every other prompt as the estimate, and records what it is sent.
struct Dense {
    requests: Mutex<Vec<String>>,
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for Dense {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let prompt =
            lattice_core::application::services::model_contract::test_support::prompt_of(request);
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(prompt);
        }
        Ok(CompletionResponse::from_text("{}"))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Dense {
    fn model_name(&self) -> &str {
        "dense"
    }

    fn max_context_tokens(&self) -> usize {
        8_192
    }

    fn enforces(&self, _schema: &Schema) -> bool {
        false
    }
}

#[async_trait]
impl lattice_core::application::ports::TokenCounting for Dense {
    fn count_tokens(&self, text: &str) -> usize {
        text.chars().count() / 4
    }

    async fn count_tokens_exact(&self, text: &str) -> Result<usize> {
        let estimate = self.count_tokens(text);
        Ok(if text.contains(TIDE_MARK) {
            estimate * 10
        } else {
            estimate
        })
    }

    fn counts_tokens_exactly(&self) -> bool {
        true
    }
}

impl lattice_core::application::ports::BackendTelemetry for Dense {}

impl lattice_core::application::ports::PromptCacheControl for Dense {}

#[tokio::test]
async fn a_recall_whose_first_section_does_not_fit_by_the_count_is_refused_without_asking(
) -> Result<()> {
    let seeded = seed("Why tides rise", &[], |_| {
        vec![
            block(
                LearningBlockKind::Explanation,
                "Springs and neaps",
                &format!(
                    "In a month, {TIDE_MARK}, because the sun and the moon then pull along one line. {}",
                    "The two pulls add up. ".repeat(260)
                ),
                &[],
            ),
            block(LearningBlockKind::Recap, "Takeaways", "- Two pulls add up.", &[]),
        ]
    })
    .await?;
    let llm = Dense {
        requests: Mutex::new(Vec::new()),
    };

    let refused = critique_response(
        &seeded.db,
        &llm,
        &critique_request(
            &seeded,
            from_memory("The sun and moon pull together twice a month."),
        ),
    )
    .await
    .unwrap_err();

    assert!(
        matches!(refused, AppError::WindowTooSmall(_)),
        "{refused:?}"
    );
    assert!(
        llm.requests
            .lock()
            .is_ok_and(|requests| requests.is_empty()),
        "nothing was asked of a model that cannot hold what it would judge against"
    );
    Ok(())
}

fn seven_notes(prefix: &str) -> Vec<serde_json::Value> {
    (1..=7)
        .map(|n| json!({"text": format!("{prefix} {n}")}))
        .collect()
}

fn five_notes(prefix: &str) -> Vec<serde_json::Value> {
    (1..=5)
        .map(|n| json!({"text": format!("{prefix} {n} of the clearest")}))
        .collect()
}

fn notes_reply(strengths: Vec<serde_json::Value>, gaps: Vec<serde_json::Value>) -> String {
    json!({
        "verdict": "partial",
        "summary": "You named the main cause and left out how the others depend on it.",
        "strengths": strengths,
        "gaps": gaps,
        "followUpQuestion": "",
    })
    .to_string()
}

/// Judges a check answer by a model that first writes seven strengths and then five.
async fn judged_after_seven_notes(
    model: ScriptedModel,
) -> Result<(LessonResponseCritiqueDto, usize)> {
    let seeded = bread().await?;
    let critique = critique_response(
        &seeded.db,
        &model,
        &critique_request(&seeded, answer_check(1, "The yeast gets lazy.")),
    )
    .await?;
    let asked = model.count::<LessonResponseCritique>();
    Ok((critique, asked))
}

#[tokio::test]
async fn more_notes_than_a_critique_names_are_corrected_where_the_backend_holds_lengths(
) -> Result<()> {
    let model = ScriptedModel::new()
        .enforcing()
        .on_request::<LessonResponseCritique>(|_, nth| {
            reply(if nth == 0 {
                notes_reply(seven_notes("Strength"), vec![])
            } else {
                notes_reply(five_notes("Strength"), vec![])
            })
        });

    let (critique, asked) = judged_after_seven_notes(model).await?;

    assert_eq!(asked, 2, "the seven were sent back, not cut");
    assert_eq!(critique.strengths.len(), 5);
    assert_eq!(critique.strengths[0], "Strength 1 of the clearest");
    Ok(())
}

#[tokio::test]
async fn more_notes_than_a_critique_names_are_corrected_where_it_does_not() -> Result<()> {
    let model = ScriptedModel::new().on_request::<LessonResponseCritique>(|_, nth| {
        reply(if nth == 0 {
            notes_reply(vec![], seven_notes("Gap"))
        } else {
            notes_reply(vec![], five_notes("Gap"))
        })
    });

    let (critique, asked) = judged_after_seven_notes(model).await?;

    assert_eq!(asked, 2, "the seven were sent back, not cut");
    assert_eq!(critique.gaps.len(), 5);
    assert_eq!(critique.gaps[0], "Gap 1 of the clearest");
    Ok(())
}
