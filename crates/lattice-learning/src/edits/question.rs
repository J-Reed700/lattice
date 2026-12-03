//! The `learning.question` content kind: opening, validating, and writing
//! one bank or lesson question by its candidate ID.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::assessment_engine::checks::{
    comparable, validate_candidate, MULTI_SELECT_OPTIONS, SINGLE_CHOICE_OPTIONS, TRUE_FALSE,
};
use crate::assessment_engine::{
    LearningAssessmentCandidate, LearningAssessmentKey, LearningItemFormat,
};
use crate::assessment_generation::StoredItem;
use crate::assessment_repository::{
    content_hash, CandidateReviewStatus, LearningAssessmentRepository, StoredCandidate,
};
use crate::edits::editability_for;
use crate::edits::keys::{self, affected, learning_scope};
use crate::lessons::claim_reviews::repository::{blocks, questions};
use lattice_core::shared::edits::{
    Change, ContentKind, EditRegistry, Editability, FieldProblem, FieldSpec, Loaded, TextFormat,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Reading, WriteTx};

pub const IN_A_QUIZ: &str =
    "This question is in a quiz you have started. Finish or submit the quiz before editing it.";
pub const KEPT_AS_ASKED: &str = "Quizzes already submitted keep the question as it was asked.";
pub const REPORTED: &str = "This question was reported.";
pub const NO_RIGHT: &str = "Mark a choice as the right answer.";
pub const SAME_CHOICES: &str = "Two choices say the same thing.";
pub const SAME_QUESTION: &str = "Another question in this course has the same prompt and choices.";

struct QuestionKind;

pub(crate) fn register(registry: &mut EditRegistry) -> Result<()> {
    registry.add_kind(Arc::new(QuestionKind))
}

/// Where a lesson's own question sits in the claim ledger, if it belongs to one.
pub(crate) struct LedgerUnit {
    pub lesson_id: String,
    pub unit_index: usize,
    pub format: LearningItemFormat,
}

pub(crate) async fn ledger_unit(
    unit: &mut Reading<'_>,
    candidate_id: &str,
) -> Result<Option<LedgerUnit>> {
    let Some(home) = questions::question_home(&mut *unit, candidate_id).await? else {
        return Ok(None);
    };
    let Some(lesson_id) = home.lesson_id else {
        return Ok(None);
    };
    let lesson_items = questions::lesson_questions(&mut *unit, &lesson_id).await?;
    let Some(position) = lesson_items.iter().position(|item| item.id == candidate_id) else {
        return Ok(None);
    };
    let Some(stored) = LearningAssessmentRepository::find_stored_candidate_in(
        &mut *unit,
        &home.program_id,
        candidate_id,
    )
    .await?
    else {
        return Ok(None);
    };
    let sections =
        usize::try_from(blocks::section_count(&mut *unit, &lesson_id).await?).unwrap_or(usize::MAX);
    Ok(Some(LedgerUnit {
        lesson_id,
        unit_index: sections.saturating_add(position),
        format: stored.candidate.format,
    }))
}

/// One mapping between a claim ledger field and a JSON Pointer inside `learning.question`.
#[derive(Clone, Copy)]
enum FieldTarget {
    Fixed {
        ledger: &'static str,
        pointer: &'static str,
    },
    Indexed {
        ledger_prefix: &'static str,
        pointer_prefix: &'static str,
        pointer_suffix: &'static str,
    },
}

const COMMON_FIELDS: &[FieldTarget] = &[
    FieldTarget::Fixed {
        ledger: "prompt",
        pointer: "/prompt",
    },
    FieldTarget::Fixed {
        ledger: "explanation",
        pointer: "/explanation",
    },
];

const CHOICE_FIELDS: &[FieldTarget] = &[
    FieldTarget::Fixed {
        ledger: "prompt",
        pointer: "/prompt",
    },
    FieldTarget::Indexed {
        ledger_prefix: "options/",
        pointer_prefix: "/choices/",
        pointer_suffix: "/text",
    },
    FieldTarget::Fixed {
        ledger: "explanation",
        pointer: "/explanation",
    },
    FieldTarget::Indexed {
        ledger_prefix: "rationales/",
        pointer_prefix: "/choices/",
        pointer_suffix: "/rationale",
    },
];

const TRUE_FALSE_FIELDS: &[FieldTarget] = &[
    FieldTarget::Fixed {
        ledger: "prompt",
        pointer: "/prompt",
    },
    FieldTarget::Fixed {
        ledger: "options/0",
        pointer: "/answer",
    },
    FieldTarget::Fixed {
        ledger: "options/1",
        pointer: "/answer",
    },
    FieldTarget::Fixed {
        ledger: "explanation",
        pointer: "/explanation",
    },
];

fn field_targets(format: LearningItemFormat) -> &'static [FieldTarget] {
    match format {
        LearningItemFormat::SingleChoice | LearningItemFormat::MultiSelect => CHOICE_FIELDS,
        LearningItemFormat::TrueFalse => TRUE_FALSE_FIELDS,
        _ => COMMON_FIELDS,
    }
}

/// Maps a claim location field name to its JSON Pointer inside `learning.question`.
pub(crate) fn document_path(format: LearningItemFormat, field: &str) -> Option<String> {
    field_targets(format)
        .iter()
        .find_map(|target| match target {
            FieldTarget::Fixed { ledger, pointer } if *ledger == field => {
                Some((*pointer).to_owned())
            }
            FieldTarget::Indexed {
                ledger_prefix,
                pointer_prefix,
                pointer_suffix,
            } => {
                let index = field.strip_prefix(ledger_prefix)?;
                (!index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| format!("{pointer_prefix}{index}{pointer_suffix}"))
            }
            _ => None,
        })
}

/// Extracts `(prompt, body_text, ledger_fields)` from a `learning.question` document using
/// the same per-format field table as [`document_path`].
pub(crate) fn question_fields(
    format: LearningItemFormat,
    doc: &Value,
) -> (String, String, Vec<(String, String)>) {
    let mut prompt = String::new();
    let mut body_parts = Vec::new();
    let mut fields = Vec::new();
    let choice_count = doc
        .get("choices")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);

    for target in field_targets(format) {
        match *target {
            FieldTarget::Fixed { ledger, pointer } => {
                let value = if format == LearningItemFormat::TrueFalse && pointer == "/answer" {
                    let slot = ledger
                        .strip_prefix("options/")
                        .and_then(|raw| raw.parse::<usize>().ok());
                    slot.and_then(|idx| TRUE_FALSE.get(idx))
                        .copied()
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    doc.pointer(pointer)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                if ledger == "prompt" {
                    prompt = value.clone();
                } else {
                    body_parts.push(value.clone());
                }
                fields.push((ledger.to_owned(), value));
            }
            FieldTarget::Indexed {
                ledger_prefix,
                pointer_prefix,
                pointer_suffix,
            } => {
                let values: Vec<String> = (0..choice_count)
                    .map(|slot| {
                        let ptr = format!("{pointer_prefix}{slot}{pointer_suffix}");
                        doc.pointer(&ptr)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .collect();
                if ledger_prefix == "rationales/"
                    && values.iter().all(|reason| reason.trim().is_empty())
                {
                    continue;
                }
                for (slot, value) in values.into_iter().enumerate() {
                    body_parts.push(value.clone());
                    fields.push((format!("{ledger_prefix}{slot}"), value));
                }
            }
        }
    }

    (prompt, body_parts.join("\n\n"), fields)
}

pub(crate) fn document_of(stored: &StoredCandidate) -> Value {
    let candidate = &stored.candidate;
    match candidate.format {
        LearningItemFormat::SingleChoice | LearningItemFormat::MultiSelect => {
            let choices: Vec<Value> = candidate
                .options
                .iter()
                .enumerate()
                .map(|(index, text)| {
                    let correct = match &candidate.key {
                        LearningAssessmentKey::Choice(right) => *right == index,
                        LearningAssessmentKey::Choices(rights) => rights.contains(&index),
                        _ => false,
                    };
                    let rationale = candidate
                        .distractor_rationales
                        .get(index)
                        .cloned()
                        .unwrap_or_default();
                    json!({
                        "text": text,
                        "correct": correct,
                        "rationale": rationale,
                    })
                })
                .collect();
            json!({
                "prompt": candidate.prompt,
                "choices": choices,
                "explanation": candidate.explanation,
            })
        }
        LearningItemFormat::TrueFalse => {
            let answer = match candidate.key {
                LearningAssessmentKey::Choice(0) => 0usize,
                _ => 1usize,
            };
            json!({
                "prompt": candidate.prompt,
                "answer": answer,
                "explanation": candidate.explanation,
            })
        }
        _ => json!({
            "prompt": candidate.prompt,
            "explanation": candidate.explanation,
        }),
    }
}

pub(crate) struct Composed {
    pub prompt: String,
    pub options: Option<Vec<String>>,
    pub key: Option<LearningAssessmentKey>,
    pub explanation: String,
    pub rationales: Vec<String>,
}

pub(crate) fn composed(
    stored: &StoredCandidate,
    document: &Value,
) -> std::result::Result<Composed, Vec<FieldProblem>> {
    let mut problems = Vec::new();
    let prompt = match document.get("prompt").and_then(Value::as_str) {
        Some(text) => text.to_owned(),
        None => {
            problems.push(FieldProblem {
                path: Some("/prompt".into()),
                message: "Question prompt must be text.".into(),
            });
            String::new()
        }
    };
    let explanation = match document.get("explanation").and_then(Value::as_str) {
        Some(text) => text.to_owned(),
        None => {
            problems.push(FieldProblem {
                path: Some("/explanation".into()),
                message: "Question explanation must be text.".into(),
            });
            String::new()
        }
    };

    let mut options = None;
    let mut key = None;
    let mut rationales = stored.candidate.distractor_rationales.clone();

    match stored.candidate.format {
        LearningItemFormat::SingleChoice | LearningItemFormat::MultiSelect => {
            let Some(raw_choices) = document.get("choices").and_then(Value::as_array) else {
                problems.push(FieldProblem {
                    path: Some("/choices".into()),
                    message: "Choices must be a list.".into(),
                });
                return Err(problems);
            };
            let mut texts = Vec::with_capacity(raw_choices.len());
            let mut rights = Vec::new();
            let mut parsed_rationales = Vec::with_capacity(raw_choices.len());
            for (index, item) in raw_choices.iter().enumerate() {
                let text = item
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let correct = item
                    .get("correct")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let rationale = item
                    .get("rationale")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                texts.push(text);
                if correct {
                    rights.push(index);
                }
                parsed_rationales.push(rationale);
            }

            if rights.is_empty() {
                problems.push(FieldProblem {
                    path: Some("/choices".into()),
                    message: NO_RIGHT.into(),
                });
            }

            let mut seen = HashSet::new();
            for (index, text) in texts.iter().enumerate() {
                if !seen.insert(comparable(text)) {
                    problems.push(FieldProblem {
                        path: Some(format!("/choices/{index}/text")),
                        message: SAME_CHOICES.into(),
                    });
                }
            }

            if problems.is_empty() {
                key = Some(match stored.candidate.format {
                    LearningItemFormat::SingleChoice => {
                        let Some(&right) = rights.first() else {
                            return Err(vec![FieldProblem {
                                path: Some("/choices".into()),
                                message: NO_RIGHT.into(),
                            }]);
                        };
                        LearningAssessmentKey::Choice(right)
                    }
                    _ => {
                        LearningAssessmentKey::Choices(rights.into_iter().collect::<BTreeSet<_>>())
                    }
                });
                if stored.candidate.distractor_rationales.is_empty()
                    && parsed_rationales.iter().all(|r| r.is_empty())
                {
                    rationales = Vec::new();
                } else {
                    rationales = parsed_rationales;
                }
                options = Some(texts);
            }
        }
        LearningItemFormat::TrueFalse => match document.get("answer").and_then(Value::as_u64) {
            Some(0) => {
                key = Some(LearningAssessmentKey::Choice(0));
            }
            Some(1) => {
                key = Some(LearningAssessmentKey::Choice(1));
            }
            _ => {
                problems.push(FieldProblem {
                    path: Some("/answer".into()),
                    message: NO_RIGHT.into(),
                });
            }
        },
        _ => {}
    }

    if !problems.is_empty() {
        return Err(problems);
    }

    Ok(Composed {
        prompt,
        options,
        key,
        explanation,
        rationales,
    })
}

fn candidate_with(
    base: &LearningAssessmentCandidate,
    edited: &Composed,
) -> LearningAssessmentCandidate {
    let mut updated = base.clone();
    updated.prompt = edited.prompt.clone();
    if let Some(options) = &edited.options {
        updated.options = options.clone();
    }
    if let Some(key) = &edited.key {
        updated.key = key.clone();
    }
    updated.explanation = edited.explanation.clone();
    updated.distractor_rationales = edited.rationales.clone();
    updated
}

fn question_form(format: LearningItemFormat) -> Vec<FieldSpec> {
    let mut form = vec![FieldSpec::Text {
        path: "/prompt".into(),
        label: "Prompt".into(),
        format: TextFormat::Plain,
        required: true,
    }];
    match format {
        LearningItemFormat::SingleChoice | LearningItemFormat::MultiSelect => {
            let (min_items, max_items) = match format {
                LearningItemFormat::SingleChoice => (
                    u32::try_from(*SINGLE_CHOICE_OPTIONS.start()).unwrap_or(2),
                    u32::try_from(*SINGLE_CHOICE_OPTIONS.end()).unwrap_or(8),
                ),
                _ => (
                    u32::try_from(*MULTI_SELECT_OPTIONS.start()).unwrap_or(4),
                    u32::try_from(*MULTI_SELECT_OPTIONS.end()).unwrap_or(6),
                ),
            };
            form.push(FieldSpec::List {
                path: "/choices".into(),
                label: "Choices".into(),
                item_label: "Choice".into(),
                min_items,
                max_items: Some(max_items),
                item: vec![
                    FieldSpec::Text {
                        path: "/text".into(),
                        label: "Choice".into(),
                        format: TextFormat::Plain,
                        required: true,
                    },
                    FieldSpec::Flag {
                        path: "/correct".into(),
                        label: "Right answer".into(),
                        exclusive: format == LearningItemFormat::SingleChoice,
                    },
                    FieldSpec::Text {
                        path: "/rationale".into(),
                        label: "Why wrong".into(),
                        format: TextFormat::Plain,
                        required: false,
                    },
                ],
            });
        }
        LearningItemFormat::TrueFalse => {
            form.push(FieldSpec::Choice {
                path: "/answer".into(),
                label: "Right answer".into(),
                options: TRUE_FALSE.iter().map(|s| (*s).to_string()).collect(),
            });
        }
        _ => {}
    }
    form.push(FieldSpec::Text {
        path: "/explanation".into(),
        label: "Explanation".into(),
        format: TextFormat::Markdown,
        required: true,
    });
    form
}

#[async_trait]
impl ContentKind for QuestionKind {
    fn name(&self) -> &'static str {
        keys::QUESTION
    }

    fn affects(&self) -> &'static [&'static str] {
        &[affected::PROGRAM, affected::QUIZZES]
    }

    async fn load(&self, unit: &mut Reading<'_>, key: &str) -> Result<Option<Loaded>> {
        let Some(home) = questions::question_home(&mut *unit, key).await? else {
            return Ok(None);
        };
        let Some(stored) = LearningAssessmentRepository::find_stored_candidate_in(
            &mut *unit,
            &home.program_id,
            key,
        )
        .await?
        else {
            return Ok(None);
        };
        let place = questions::place_of(&mut *unit, key).await?;

        let editability = match editability_for(home.review_state) {
            Editability::Editable if place.in_open_quiz => Editability::NotNow {
                reason: IN_A_QUIZ.into(),
            },
            other => other,
        };

        let mut notes = Vec::new();
        if place.on_a_submitted_quiz {
            notes.push(KEPT_AS_ASKED.into());
        }
        if home.review_status == CandidateReviewStatus::Reported || home.has_reports {
            notes.push(REPORTED.into());
        }

        Ok(Some(Loaded {
            label: format!("Question: {}", stored.candidate.prompt),
            scope: learning_scope(&home.program_id),
            editability,
            form: question_form(stored.candidate.format),
            document: document_of(&stored),
            notes,
        }))
    }

    async fn check(
        &self,
        unit: &mut Reading<'_>,
        key: &str,
        _before: &Value,
        after: &Value,
    ) -> Result<Vec<FieldProblem>> {
        let Some(home) = questions::question_home(&mut *unit, key).await? else {
            return Ok(Vec::new());
        };
        let Some(stored) = LearningAssessmentRepository::find_stored_candidate_in(
            &mut *unit,
            &home.program_id,
            key,
        )
        .await?
        else {
            return Ok(Vec::new());
        };
        let edited = match composed(&stored, after) {
            Ok(edited) => edited,
            Err(problems) => return Ok(problems),
        };
        let candidate = candidate_with(&stored.candidate, &edited);
        if let Err(err) = validate_candidate(&candidate) {
            return match err {
                AppError::InvalidInput(message) | AppError::InvalidState(message) => {
                    Ok(vec![FieldProblem {
                        path: None,
                        message,
                    }])
                }
                other => Err(other),
            };
        }
        let token = content_hash(&StoredItem::from(candidate));
        if questions::token_taken_by_another(&mut *unit, &home.program_id, key, &token).await? {
            return Ok(vec![FieldProblem {
                path: None,
                message: SAME_QUESTION.into(),
            }]);
        }
        Ok(Vec::new())
    }

    async fn store(&self, tx: &mut WriteTx, change: &Change<'_>) -> Result<()> {
        let key = &change.content.key;
        let home = questions::question_home(&mut *tx, key)
            .await?
            .ok_or_else(|| AppError::NotFound("Question not found.".into()))?;
        let stored =
            LearningAssessmentRepository::find_stored_candidate_in(&mut *tx, &home.program_id, key)
                .await?
                .ok_or_else(|| AppError::NotFound("Question not found.".into()))?;
        let edited = composed(&stored, change.after).map_err(|problems| {
            let message = problems
                .into_iter()
                .map(|p| p.message)
                .collect::<Vec<_>>()
                .join(" ");
            AppError::InvalidInput(message)
        })?;
        let candidate = candidate_with(&stored.candidate, &edited);
        let token = content_hash(&StoredItem::from(candidate));
        let options_json = edited
            .options
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let key_json = edited.key.as_ref().map(serde_json::to_string).transpose()?;
        let rationales_json = serde_json::to_string(&edited.rationales)?;
        questions::write_question(tx, key, &edited.prompt, options_json.as_deref(), &token).await?;
        questions::write_answer_key(
            tx,
            key,
            &edited.explanation,
            key_json.as_deref(),
            &rationales_json,
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_path_maps_rationales_and_options_to_choice_pointers() {
        assert_eq!(
            document_path(LearningItemFormat::SingleChoice, "prompt").as_deref(),
            Some("/prompt")
        );
        assert_eq!(
            document_path(LearningItemFormat::SingleChoice, "options/1").as_deref(),
            Some("/choices/1/text")
        );
        assert_eq!(
            document_path(LearningItemFormat::SingleChoice, "rationales/1").as_deref(),
            Some("/choices/1/rationale")
        );
        assert_eq!(
            document_path(LearningItemFormat::MultiSelect, "rationales/0").as_deref(),
            Some("/choices/0/rationale")
        );
        assert_eq!(
            document_path(LearningItemFormat::SingleChoice, "explanation").as_deref(),
            Some("/explanation")
        );
        assert_eq!(
            document_path(LearningItemFormat::TrueFalse, "options/0").as_deref(),
            Some("/answer")
        );
        assert_eq!(
            document_path(LearningItemFormat::ShortAnswer, "rubric/0/description"),
            None
        );
    }

    #[test]
    fn question_fields_reads_every_pointer_from_the_shared_table() {
        let doc = json!({
            "prompt": "Which holds?",
            "choices": [
                { "text": "A", "correct": true, "rationale": "" },
                { "text": "B", "correct": false, "rationale": "B is backwards." }
            ],
            "explanation": "A holds."
        });
        let (prompt, body, fields) = question_fields(LearningItemFormat::SingleChoice, &doc);
        assert_eq!(prompt, "Which holds?");
        assert_eq!(body, "A\n\nB\n\nA holds.\n\n\n\nB is backwards.");
        assert_eq!(
            fields,
            vec![
                ("prompt".into(), "Which holds?".into()),
                ("options/0".into(), "A".into()),
                ("options/1".into(), "B".into()),
                ("explanation".into(), "A holds.".into()),
                ("rationales/0".into(), "".into()),
                ("rationales/1".into(), "B is backwards.".into()),
            ]
        );
        for (ledger_field, value) in fields {
            let ptr = document_path(LearningItemFormat::SingleChoice, &ledger_field)
                .expect("every extracted field has a document path");
            assert_eq!(
                doc.pointer(&ptr).and_then(Value::as_str),
                Some(value.as_str())
            );
        }
    }
}
