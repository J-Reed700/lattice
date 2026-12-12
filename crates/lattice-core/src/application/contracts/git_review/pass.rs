//! What "Review with AI" does for a change (design §10.9).
//!
//! A change that fits one chat turn is reviewed in the chat, as always. One
//! that does not is read by a background pass, one model call for each file
//! or small group of files, which drafts its comments as it goes. This is the
//! answer to asking for the review: which of the two it is, and what the pass
//! was started on.

use serde::{Deserialize, Serialize};

/// How a review with AI runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AiPassModeDto {
    /// The change fits one turn. Nothing was started: the message to send in
    /// the review's chat is the one `git_review_compose_ai_pass` composes.
    Turn,
    /// The change is too large for one turn. A background pass was started
    /// and reports on `jobs://status`.
    Job,
}

/// The outcome of asking for a review with AI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AiPassDto {
    pub mode: AiPassModeDto,
    /// Files the review covers: for a turn, the files the filter shows; for
    /// a pass, the files it reads (binary, generated and submodule files are
    /// not read, and a pass reads at most a fixed number).
    pub files: u32,
    /// Files the filter shows that the pass does not read, and why is in its
    /// final message. Zero for a turn.
    pub not_covered: u32,
    /// The pass's job, for `jobs://status` and for cancelling it. `None` for
    /// a turn.
    pub job_id: Option<String>,
    /// Whether a second model call checks each draft against its lines before
    /// it is written. `false` for a turn.
    pub verify: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_names_are_the_pages() {
        let json = serde_json::to_value(AiPassDto {
            mode: AiPassModeDto::Job,
            files: 45,
            not_covered: 3,
            job_id: Some("j1".to_owned()),
            verify: true,
        })
        .unwrap();
        assert_eq!(json["mode"], "job");
        assert_eq!(json["notCovered"], 3);
        assert_eq!(json["jobId"], "j1");
        assert_eq!(
            serde_json::to_value(AiPassModeDto::Turn).unwrap(),
            serde_json::json!("turn")
        );
    }
}
