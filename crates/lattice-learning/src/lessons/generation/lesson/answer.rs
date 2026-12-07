//! The lesson writer's answer, written in three stages: the contracts and what
//! each is told. What the stages are shown is `input`, what they write is
//! `schema`, how each is asked and accepted is `stages`, and the saved draft it
//! becomes is `draft`.

use super::depth_layers;
use lattice_core::application::ports::LLMPort;
use lattice_core::application::services::model_contract::ask::{self, Answered, Says};
use lattice_core::application::services::model_contract::shown::Scope;
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::shared::error::Result;
use serde_json::{json, Map, Value};

mod draft;
mod input;
mod schema;
#[cfg(test)]
mod scripted;
mod stages;
mod written;

use input::FollowupInput;
pub(super) use input::Input;
#[cfg(test)]
pub(crate) use scripted::scripted_lesson;
pub(super) use stages::{brief_tokens, write};

/// Output reserve for Stage 2 (`LessonClosingWriter`) and Stage 3 (`LessonQuestionsWriter`).
const CLOSING_OUTPUT_RESERVE: usize = 6_000;
const QUESTIONS_OUTPUT_RESERVE: usize = 6_000;

/// What the writer is told about the bracketed handles it reads in the sources'
/// excerpts: they point at excerpt sentences and are never part of what a
/// learner reads.
const HANDLES_STAY_OUT: &str = "The bracketed excerpt handles inside sources' excerpts are for cites and citations only: never write those bracketed handles inside learner-facing text.";

/// The sentence that closes every stage's form: how an entry of citations is written.
macro_rules! citations_sentence {
    () => {
        "Each entry of citations has the sentence it cites and, in cites, the handles of the excerpt sentences that state it."
    };
}

/// What Stage 1 (`LessonTeachingWriter`) is asked, in the last key of its task.
const TEACHING_FORM: &str = concat!(
    "Write the lesson's core teaching sections as one object. ideas lists the lesson's core ideas in teaching order, each with its sections in teaching order: every section has a kind (explanation, worked_example, contrast or check), a title, a body, cites and citations. Build each idea in ",
    depth_layers!(),
    ". Solve each check yourself before writing its reveal. ",
    citations_sentence!()
);

/// What Stage 2 (`LessonClosingWriter`) is asked, in the last key of its task.
const CLOSING_FORM: &str = concat!(
    "Write the lesson's closing sections as one object, building directly on the authored teaching sections in writtenTeaching. guidedPractice, independentPractice, reflection and recap are one section each, written in their own fields; the two practice sections also have a rubric of criteria, each with a title, a description and a dimension. Solve every exercise yourself before settling its steps and rubric. ",
    citations_sentence!()
);

/// What Stage 3 (`LessonQuestionsWriter`) is asked, in the last key of its task.
const QUESTIONS_FORM: &str = concat!(
    "Write the lesson's assessment questions as one object, testing only what the authored teaching sections in writtenTeaching (and earlier lessons in coursePlan) teach. questions lists the questions, each with a kind, a prompt, the wrong choices in wrong (each with its option and its reason), then the right choice in right, an explanation, cites and citations. Solve every question yourself before settling its answer and explanation. ",
    citations_sentence!()
);

/// Stage 1 authoring call: the lesson's core ideas (`explanation`, `worked_example`, `contrast`, `check`).
pub(crate) struct LessonTeachingWriter;

impl Contract for LessonTeachingWriter {
    const ID: ContractId = ContractId::new("lesson-teaching-writer");
    type Input = Input;
}

/// Stage 2 authoring call: `guidedPractice`, `independentPractice`, `reflection`, and `recap`.
pub(crate) struct LessonClosingWriter;

impl Contract for LessonClosingWriter {
    const ID: ContractId = ContractId::new("lesson-closing-writer");
    type Input = FollowupInput;
}

/// Stage 3 authoring call: the lesson's assessment questions grounded in `writtenTeaching`.
pub(crate) struct LessonQuestionsWriter;

impl Contract for LessonQuestionsWriter {
    const ID: ContractId = ContractId::new("lesson-questions-writer");
    type Input = FollowupInput;
}

/// What a stage says: the shared system text, `task` with the stage's `form`,
/// and the stage's output reserve.
fn stage_says(mut task: Map<String, Value>, form: &str, output_tokens: usize) -> Says {
    task.insert("stageInstructions".into(), json!(form));
    let mut says = Says::new(
        shared_system_instructions(),
        Value::Object(task).to_string(),
    );
    says.output_tokens = output_tokens;
    says
}

/// The system message of every stage.
fn shared_system_instructions() -> String {
    format!(
        "{} {HANDLES_STAY_OUT}",
        super::lesson_system_with(&super::writer_grounding())
    )
}

/// The most tokens of written teaching the follow-up stages are required to have room for.
const WRITTEN_TEACHING_ROOM: usize = 6_000;

/// The written teaching's share of the window, as the number of equal parts the
/// window is cut into: the teaching is required to have room for one of them.
const TEACHING_ROOM_WINDOW_DIVISOR: usize = 5;

/// The room a follow-up stage's request must leave for the written teaching:
/// the window divided by [`TEACHING_ROOM_WINDOW_DIVISOR`], at most
/// [`WRITTEN_TEACHING_ROOM`]. With less, the stage would build on too little of
/// what was taught.
fn teaching_room(llm: &dyn LLMPort) -> usize {
    (llm.max_context_tokens() / TEACHING_ROOM_WINDOW_DIVISOR).min(WRITTEN_TEACHING_ROOM)
}

/// Whether the writer's request for `input` fits Stage 1 with `reserve` and
/// leaves the follow-up stages the room they need for the teaching. No teaching
/// is written yet, so the follow-up requests are measured without its sections;
/// a window within the few tokens their kinds and titles take of the least that
/// passes is refused when a follow-up stage is asked, with the same error. A
/// request that cannot be built is an error, not one that does not fit.
pub(super) async fn fits(llm: &dyn LLMPort, input: &Input, reserve: usize) -> Result<bool> {
    let says = request(input)?;
    if !crate::generation::fits(llm, &says.instructions, &says.task, reserve).await {
        return Ok(false);
    }
    let followup = FollowupInput::of(llm, input, &[])?;
    let options = crate::model_call::authoring_options();
    Ok(
        ask::leaves_least_room::<LessonClosingWriter>(llm, &followup, &options)?
            && ask::leaves_least_room::<LessonQuestionsWriter>(llm, &followup, &options)?,
    )
}

/// What the teaching writer is sent for `input`.
pub(super) fn request(input: &Input) -> Result<Says> {
    let mut scope = Scope::for_question();
    LessonTeachingWriter::says(input, &mut scope.request())
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
