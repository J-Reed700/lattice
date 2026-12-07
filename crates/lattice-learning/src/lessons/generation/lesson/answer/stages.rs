//! The writer's three stages: what each is asked and accepts, what each
//! reasons through before it answers, the order they are written in, and what
//! each saves.

use super::draft::quotes_of;
use super::input::{build_base_task, followup_task, FollowupInput, Input};
use super::schema::{
    ClosingDraft, Criterion, Part, QuestionsDraft, Teaching, TeachingDraft, IDEAS, QUESTIONS,
    SECTIONS, WRONG,
};
use super::{
    stage_says, teaching_room, LessonClosingWriter, LessonQuestionsWriter, LessonTeachingWriter,
    CLOSING_FORM, CLOSING_OUTPUT_RESERVE, QUESTIONS_FORM, QUESTIONS_OUTPUT_RESERVE, TEACHING_FORM,
};
use crate::lesson_drafts::staged;
use crate::lessons::rows::Quotes;
use crate::lessons::structured_call::{Asking, CallKind, ReasonFirst};
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::ask::{
    self, ask, Alone, Answered, Refusal, Says, Settled,
};
use lattice_core::application::services::model_contract::shape::{self, Shape, Single};
use lattice_core::application::services::model_contract::shown::{Scope, Showing};
use lattice_core::application::services::model_contract::Contract;
use lattice_core::shared::error::Result;
use serde_json::{json, Value};

/// What every stage reasons through before it answers: the same for all three,
/// so their requests share the system message; each stage's own instructions
/// end its task.
pub(super) const DRAFT_BRIEF: &str = "Work through only the part of the lesson that stageInstructions asks for, as the requirements say for it; the lesson's other parts are written in their own stages.";

/// What the stages reason through for `input`, which cites its sources when it shows any.
fn draft_brief(input: &Input) -> String {
    if input.sources.is_empty() {
        DRAFT_BRIEF.to_owned()
    } else {
        format!("{DRAFT_BRIEF}{}", crate::generation::CITATION_DRAFT_BRIEF)
    }
}

/// Token cost of the brief the stages reason through, with the citation brief, for evidence sizing.
pub(in super::super) fn brief_tokens(llm: &dyn LLMPort) -> usize {
    llm.count_tokens(DRAFT_BRIEF) + llm.count_tokens(crate::generation::CITATION_DRAFT_BRIEF)
}

/// A stage of the writer: how a job reports it, what the reasoning step calls
/// its work, what its saved checkpoint is keyed by and the part of its answer
/// the saved lesson keeps.
pub(super) trait WriterStage: Answered<Answer: Single> {
    /// What the job's progress says while the stage is written.
    const PROGRESS: &'static str;
    /// What the reasoning step calls the stage's work.
    const SUBJECT: &'static str;

    /// The checkpoint holding what the stage wrote for `input` in the lesson
    /// written from `input_hash`. It is derived from what the stage is sent,
    /// so a saved stage is resumed only for the request it was written for.
    fn key(input_hash: &str, input: &Self::Input) -> String;

    /// The blocks or questions the saved lesson keeps of the stage's `statement`.
    fn saved(statement: &<Self::Answer as Shape>::Statement, quotes: &Quotes) -> Vec<Value>;
}

impl WriterStage for LessonTeachingWriter {
    const PROGRESS: &'static str = "Writing core teaching sections";
    const SUBJECT: &'static str = "the lesson's core teaching";

    /// The input of Stage 1 is the lesson's own, which `input_hash` already names.
    fn key(input_hash: &str, _input: &Input) -> String {
        format!("{input_hash}:{}", Self::ID.as_str())
    }

    fn saved(draft: &TeachingDraft, quotes: &Quotes) -> Vec<Value> {
        draft.stored_blocks(quotes)
    }
}

impl WriterStage for LessonClosingWriter {
    const PROGRESS: &'static str = "Writing practice, reflection and recap";
    const SUBJECT: &'static str = "the lesson's closing sections";

    fn key(input_hash: &str, input: &FollowupInput) -> String {
        input.key(Self::ID, input_hash)
    }

    fn saved(draft: &ClosingDraft, quotes: &Quotes) -> Vec<Value> {
        draft.stored_blocks(quotes)
    }
}

impl WriterStage for LessonQuestionsWriter {
    const PROGRESS: &'static str = "Writing assessment questions";
    const SUBJECT: &'static str = "the lesson's assessment questions";

    fn key(input_hash: &str, input: &FollowupInput) -> String {
        input.key(Self::ID, input_hash)
    }

    fn saved(draft: &QuestionsDraft, quotes: &Quotes) -> Vec<Value> {
        draft.stored_questions(quotes)
    }
}

/// Asks stage `C` for its part of the lesson, reasoning through `brief` first.
pub(super) async fn authored<C: WriterStage>(
    llm: &dyn LLMPort,
    input: &C::Input,
    brief: &str,
) -> Result<<C::Answer as Shape>::Statement> {
    let asking = Asking {
        progress: None,
        reasoning: Some(ReasonFirst {
            kind: CallKind::Authoring,
            subject: C::SUBJECT,
            brief,
        }),
    };
    match ask::<C>(
        llm,
        &asking,
        &mut Scope::for_question(),
        input,
        &crate::model_call::authoring_options(),
    )
    .await?
    {
        Settled::Answered(statement) => Ok(statement),
        Settled::Unanswered(why) => Err(ask::failed(&why)),
    }
}

/// What stage `C` writes for `input`, as the saved lesson keeps it: saved
/// under [`WriterStage::key`], so an interrupted job resumes without writing it again.
async fn write_stage<C: WriterStage>(
    llm: &dyn LLMPort,
    input_hash: &str,
    input: &C::Input,
    brief: &str,
    quotes: &Quotes,
) -> Result<Vec<Value>> {
    staged(&C::key(input_hash, input), async {
        crate::lesson_progress::stage(C::PROGRESS);
        let statement = authored::<C>(llm, input, brief).await?;
        Ok(C::saved(&statement, quotes))
    })
    .await
}

/// Asks the writer in three focused stages (`LessonTeachingWriter`,
/// `LessonClosingWriter`, `LessonQuestionsWriter`) and returns the assembled
/// stored draft. Inside a lesson job each stage is saved, so an interrupted job
/// resumes without writing a completed stage again.
pub(in super::super) async fn write(
    llm: &dyn LLMPort,
    input: &Input,
    input_hash: &str,
) -> Result<String> {
    let quotes = quotes_of(input);
    let brief = draft_brief(input);
    let mut blocks =
        write_stage::<LessonTeachingWriter>(llm, input_hash, input, &brief, &quotes).await?;
    let followup = FollowupInput::of(llm, input, &blocks)?;
    let closing =
        write_stage::<LessonClosingWriter>(llm, input_hash, &followup, &brief, &quotes).await?;
    let questions =
        write_stage::<LessonQuestionsWriter>(llm, input_hash, &followup, &brief, &quotes).await?;
    blocks.extend(closing);
    Ok(json!({"blocks": blocks, "questions": questions}).to_string())
}

fn check_part_text(part: &Part, label: &str) -> std::result::Result<(), Refusal> {
    if part.title.trim().is_empty() || part.body.trim().is_empty() {
        return Err(Refusal(format!(
            "Write a non-empty title and body for {label}."
        )));
    }
    Ok(())
}

impl Answered for LessonTeachingWriter {
    type Answer = shape::Value<TeachingDraft>;
    const ALONE: Alone = Alone::Fails;

    fn says(input: &Input, showing: &mut Showing<'_>) -> Result<Says> {
        let lengths = input.lengths;
        showing.asks(&IDEAS, lengths.ideas.0..=lengths.ideas.1);
        showing.asks(&SECTIONS, lengths.sections.0..=lengths.sections.1);
        let task = build_base_task(input, showing)?;
        Ok(stage_says(
            task,
            TEACHING_FORM,
            crate::generation::LESSON_OUTPUT_RESERVE,
        ))
    }

    fn prose(draft: &TeachingDraft) -> Vec<&str> {
        draft.prose()
    }

    fn accept(_input: &Input, draft: &TeachingDraft) -> std::result::Result<(), Refusal> {
        if draft.ideas.is_empty() {
            return Err(Refusal(
                "Include at least one core idea in ideas with its teaching sections.".into(),
            ));
        }
        let mut has_explanation = false;
        for (i, idea) in draft.ideas.iter().enumerate() {
            if idea.sections.is_empty() {
                return Err(Refusal(format!(
                    "Idea {} has no sections; write its teaching sections.",
                    i + 1
                )));
            }
            for section in &idea.sections {
                if section.kind == Teaching::Explanation {
                    has_explanation = true;
                }
                check_part_text(&section.part, section.kind.canonical().as_str())?;
            }
        }
        if !has_explanation {
            return Err(Refusal(
                "Include at least one explanation section in ideas.".into(),
            ));
        }
        Ok(())
    }
}

impl Answered for LessonClosingWriter {
    type Answer = shape::Value<ClosingDraft>;
    const ALONE: Alone = Alone::Fails;

    fn within(input: &FollowupInput, room: usize) -> Option<FollowupInput> {
        Some(input.within(room))
    }

    fn least_room(llm: &dyn LLMPort, _input: &FollowupInput) -> usize {
        teaching_room(llm)
    }

    fn says(input: &FollowupInput, showing: &mut Showing<'_>) -> Result<Says> {
        let task = followup_task(input, showing)?;
        Ok(stage_says(task, CLOSING_FORM, CLOSING_OUTPUT_RESERVE))
    }

    fn prose(draft: &ClosingDraft) -> Vec<&str> {
        draft.prose()
    }

    /// A practice is accepted only with the rubric the saved lesson keeps
    /// (`teaching::rubric`): one it would drop sends the whole lesson back
    /// to be rewritten in review.
    fn accept(_input: &FollowupInput, draft: &ClosingDraft) -> std::result::Result<(), Refusal> {
        for (practice, label) in [
            (&draft.guided, "guidedPractice"),
            (&draft.independent, "independentPractice"),
        ] {
            check_part_text(&practice.part, label)?;
            let criteria = practice.rubric.iter().map(Criterion::generated).collect();
            if crate::teaching::rubric(criteria, true).is_err() {
                return Err(Refusal(format!(
                    "Give {label} a rubric of at least one criterion, each with a title and a description, and no two criteria with the same title."
                )));
            }
        }
        check_part_text(&draft.reflection, "reflection")?;
        check_part_text(&draft.recap, "recap")?;
        Ok(())
    }
}

impl Answered for LessonQuestionsWriter {
    type Answer = shape::Value<QuestionsDraft>;
    const ALONE: Alone = Alone::Fails;

    fn within(input: &FollowupInput, room: usize) -> Option<FollowupInput> {
        Some(input.within(room))
    }

    fn least_room(llm: &dyn LLMPort, _input: &FollowupInput) -> usize {
        teaching_room(llm)
    }

    fn says(input: &FollowupInput, showing: &mut Showing<'_>) -> Result<Says> {
        let lengths = input.base.lengths;
        showing.asks(&QUESTIONS, lengths.questions.0..=lengths.questions.1);
        showing.asks(
            &WRONG,
            super::super::WRONG_CHOICES..=super::super::WRONG_CHOICES,
        );
        let task = followup_task(input, showing)?;
        Ok(stage_says(task, QUESTIONS_FORM, QUESTIONS_OUTPUT_RESERVE))
    }

    fn prose(draft: &QuestionsDraft) -> Vec<&str> {
        draft.prose()
    }

    fn accept(_input: &FollowupInput, draft: &QuestionsDraft) -> std::result::Result<(), Refusal> {
        if draft.questions.is_empty() {
            return Err(Refusal(
                "Include at least one assessment question in questions.".into(),
            ));
        }
        for (i, q) in draft.questions.iter().enumerate() {
            if q.prompt.trim().is_empty()
                || q.right.trim().is_empty()
                || q.explanation.trim().is_empty()
            {
                return Err(Refusal(format!(
                    "Question {} must have non-empty prompt, right choice, and explanation.",
                    i + 1
                )));
            }
            if q.wrong.len() != super::super::WRONG_CHOICES {
                return Err(Refusal(format!(
                    "Question {} must have exactly {} wrong choices.",
                    i + 1,
                    super::super::WRONG_CHOICES
                )));
            }
            if q.wrong.iter().any(|w| w.option.trim().is_empty()) {
                return Err(Refusal(format!(
                    "Question {} has a blank wrong option.",
                    i + 1
                )));
            }
            // A wrong choice saved without its reason is a finding that sends
            // the whole lesson back to be rewritten in review.
            if q.wrong.iter().any(|w| w.reason.trim().is_empty()) {
                return Err(Refusal(format!(
                    "Question {} has a wrong choice with no reason: give each the misconception it reflects and why it fails.",
                    i + 1
                )));
            }
        }
        Ok(())
    }
}
