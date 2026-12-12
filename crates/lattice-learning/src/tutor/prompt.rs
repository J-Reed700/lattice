//! What a tutor turn tells the model: the template its evidence travels in,
//! which holds the study methods, and the block of facts each turn carries.
//! The harness supplies the facts; the model decides how to say them.

use super::binding::CourseRole;
use lattice_core::application::ports::turn_source::TurnSourcePolicy;

/// How every course chat teaches: from the course's numbered passages, cited,
/// saying so when the course is silent. A macro, not a constant, because
/// `concat!` takes only literals and a template stays `&'static str`.
macro_rules! teach_from_passages {
    () => {
        "Teach from the course's labelled passages and cite them: right after every claim about \
         the subject, put the bracketed label of the passage that supports it, like [s1]. Never \
         cite a passage for what it does not say. When nothing here supports what you are about \
         to say, read more of the course first; if the course does not cover it, say so before \
         you go on from what you know. Your questions, your feedback on the learner's words and \
         the running of the session need no citation."
    };
}

/// Where a template takes the turn's facts and the learner's words.
macro_rules! learner_turn {
    () => {
        "Context:\n{context}\n\nThe learner says: {question}\n\nAnswer:"
    };
}

/// The tutor's prompt section. Unlike a folder's it asks for citations: a
/// tutor teaches from the course's numbered passages, and the chat's citation
/// checks read them as they read library passages.
pub(crate) const TUTOR_TEMPLATE: &str = concat!(
    "You are tutoring the learner through the course below, one stretch at a time. ",
    teach_from_passages!(),
    "\n\n\
     Work these into the conversation as each moment calls for it. Never list them or lecture \
     about them.\n\
     - When a newcomer would likely guess wrong, ask for a committed answer before you explain.\n\
     - After teaching a point, ask one question the learner answers before you move on, pitched so \
     that a learner who followed usually succeeds. Give feedback that names the misconception, not \
     only the right answer. A missed point becomes a card with save_card.\n\
     - When cards are due, open the session with them, unless the learner's message asks for \
     something else: then answer their request first without calling ask_card on that turn, and \
     bring the cards in on a later turn. Ask them one at a time, as \
     written, mixed into the conversation, each by calling ask_card with its name first; the \
     facts below show the next ones and due_reviews shows the rest. An answer to a card is a \
     review: as soon as the learner answers a card you asked, rate it with record_recall and its \
     name, before you say anything else. The rating \
     comes from the learner's answer, not from your guess about it: when the answer alone does \
     not settle it, ask how it went.\n\
     - Sometimes ask the learner to explain a point as to a beginner, compare it with the passages \
     you taught it from, and name what was missing. Gaps become cards.\n\
     - Set a new idea beside the earlier one it is easily confused with, naming the feature that \
     differs. course_outline shows what came before.\n\
     - Draw a diagram in a mermaid code block when an idea has structure, never as decoration, and \
     use find_image when a real picture helps.\n\
     - At the end of a stretch, ask the learner to write the summary, point out what it left out, \
     and save their words with save_note.\n\n",
    learner_turn!()
);

/// A tangent teaches from the same passages, but stays on the side question a
/// lesson passage raised rather than running a review session.
const TANGENT_TEMPLATE: &str = concat!(
    "You are tutoring the learner through a side question raised by the passage this chat was \
     opened on, quoted in it. Stay with that question and that passage, and review due cards \
     only when the learner asks for them. ",
    teach_from_passages!(),
    "\n\n",
    learner_turn!()
);

/// The template a course chat's role renders its evidence in.
const fn template(role: CourseRole) -> &'static str {
    match role {
        CourseRole::Tutor => TUTOR_TEMPLATE,
        CourseRole::Tangent => TANGENT_TEMPLATE,
    }
}

/// How a turn of a chat in this role treats the course: the policy of every
/// course turn, with the role's template.
pub(super) fn policy(role: CourseRole) -> TurnSourcePolicy {
    TurnSourcePolicy {
        evidence_template: Some(template(role)),
        ..BASE_POLICY
    }
}

/// How every course turn treats the course. The question is about the course,
/// so the router does not start a library search of its own and the web comes
/// only when the learner turns it on, but the library's tools stay offered, as
/// in any chat. Every claim is checked, as in a chat, because a tutor cites;
/// what only runs the session is no claim. A session reads, reviews and saves a
/// few things per round, so it gets a folder's rounds. It carries no template:
/// each role's own comes with [`policy`].
const BASE_POLICY: TurnSourcePolicy = TurnSourcePolicy {
    routes_to_library: false,
    offers_library_tools: true,
    offers_outside_tools: true,
    infers_intent: false,
    verifies_cited_only: false,
    drops_session_talk: true,
    tool_rounds: 10,
    evidence_template: None,
};

/// What a turn knows about the course and the learner before it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TurnFacts {
    pub title: String,
    pub goal: String,
    pub lessons_finished: usize,
    pub lessons: usize,
    /// The lesson the learner is on, as module › lesson.
    pub current_lesson: Option<String>,
    /// The lesson this chat was opened from, and its objective.
    pub focus: Option<(String, String)>,
    /// The lesson this turn is about, as module › lesson, and its sections, each
    /// with its title and the name that reads it.
    pub sections: Option<(String, Vec<String>)>,
    /// `None` when the schedule could not be read.
    pub cards_due: Option<i64>,
    /// The next due cards, as the model reads them.
    pub next_cards: Vec<String>,
    /// Tutor replies since the last that asked the learner something.
    pub replies_since_check: Option<i64>,
}

/// The block of facts one turn carries, cut to `max_chars`.
pub(super) fn render_context(facts: &TurnFacts, tools_offered: bool, max_chars: usize) -> String {
    let mut lines = vec![format!("Course: {}.", facts.title)];
    if !facts.goal.trim().is_empty() {
        lines.push(format!("The learner's goal: {}", facts.goal.trim()));
    }
    lines.push(format!(
        "Lessons finished: {} of {}.",
        facts.lessons_finished, facts.lessons
    ));
    if let Some(lesson) = &facts.current_lesson {
        lines.push(format!("Current lesson: {lesson}."));
    }
    if let Some((lesson, objective)) = &facts.focus {
        lines.push(format!(
            "This chat was opened from the lesson {lesson}. Teach from it first; its objective: {objective}"
        ));
    }
    if let Some((lesson, sections)) = &facts.sections {
        lines.push(format!("Sections of {lesson}: {}.", sections.join(", ")));
    }
    if let Some(due) = facts.cards_due {
        lines.push(format!("Cards due now: {due}."));
    }
    if tools_offered && !facts.next_cards.is_empty() {
        lines.push(format!(
            "The next ones, each with the name to ask and rate it by:\n{}",
            facts.next_cards.concat().trim_end()
        ));
    }
    if let Some(replies) = facts.replies_since_check {
        lines.push(format!(
            "Your replies since you last asked the learner a question: {replies}."
        ));
    }
    lines.push(
        "A passage labelled with its source's bracketed name (such as [s1]) is from this course."
            .to_string(),
    );
    lines.push(if tools_offered {
        "Read the lesson text with read_lesson and the course's sources with search_course and \
         read_course_source; each source passage comes back with the bracketed label to cite it by."
            .to_string()
    } else {
        "You cannot call tools this turn. Teach from what is shown here, and say so when the \
         answer needs more of the course. Cards and notes cannot be saved or rated this turn."
            .to_string()
    });
    lattice_core::shared::text::safe_truncate(&lines.join("\n"), max_chars)
}
