//! Lessons capabilities owned by Learning Studio.

/// Canonical rule for what written practice/tutoring and lab runtimes can do
/// (`LESSONS-4`): single source of truth shared by the writer and reviewers.
macro_rules! practice_capabilities {
    (writer) => {
        concat!(
            "Do not describe how practice is reviewed. Never promise automatic code execution, ",
            "external peer review or expert certification. ",
            "A learner may run code in a lab after starting a supported runtime."
        )
    };
    (review) => {
        concat!(
            "Written practice and tutor feedback review text; they do not execute code or run tests. ",
            "Reject promises of automatic test execution, external peer review, or expert certification. ",
            "Separate lab activities may run code only when the learner configures and starts a runtime."
        )
    };
    (concern) => {
        concat!(
            "The lesson promises automatic test execution, external peer review or expert certification. ",
            "Written practice and tutor feedback review text only; code runs only in a separate lab runtime the learner configures and starts."
        )
    };
    (closing) => {
        concat!(
            "Written tutoring only reviews submitted text; it cannot run code/tests or provide ",
            "external peer review or expert certification. Flag any promise otherwise, even if an ",
            "earlier review missed it. Code execution requires a separate learner-started lab runtime."
        )
    };
}
pub(crate) use practice_capabilities;

mod block_kinds;
pub(crate) mod call_plan;
pub mod claim_reviews;
pub mod company_framing;
pub mod content_verification;
mod copied_wording;
#[cfg(test)]
pub(crate) mod course_generation_tests;
pub mod course_plan;
pub mod course_setup;
pub mod critique;
pub mod deepen;
#[cfg(test)]
mod depth_tests;
#[cfg(test)]
mod excerpt_copy_tests;
pub mod generation;
pub mod generation_jobs;
pub mod lesson_drafts;
pub mod lesson_evidence;
pub(crate) mod lesson_progress;
pub(crate) mod prose;
pub(crate) mod ready_lesson;
pub mod reference_collection;
pub(crate) mod repeats;
pub mod review_evidence;
pub mod review_findings;
pub(crate) mod rows;
#[cfg(test)]
mod rows_tests;
#[cfg(test)]
mod sentence_identity_tests;
pub(crate) mod shape;
pub(crate) mod structured_call;
pub mod teaching;
pub mod teaching_review;
mod text_edits;
pub(crate) mod trace;
/// The Verifier audit (lesson claim review §14). Its files live under
/// `content_verification/audit/`; declared here so that module's list stays
/// track L1's. Integration may move the declaration there.
#[path = "content_verification/audit/mod.rs"]
pub mod verifier_audit;
mod writer_excerpts;
