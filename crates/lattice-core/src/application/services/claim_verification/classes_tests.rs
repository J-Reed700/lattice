#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::classes::{Consistency, Knowledge};
use super::*;
use crate::application::ports::llm_port::{CompletionInput, CompletionResponse};
use crate::application::services::model_contract::test_support::assert_round_trip;
use crate::domain::learning::acceptance::KNOWLEDGE_SAMPLES;
use crate::shared::error::AppError;
use async_trait::async_trait;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;

/// What a scripted model does with its next request.
pub(super) enum Reply {
    Text(String),
    /// A reply, and the output tokens the backend reports for it.
    Counted(String, u64),
    Cut(String),
    Outage,
}

/// Answers each request as scripted and records every one it was sent.
pub(super) struct Scripted {
    replies: Mutex<VecDeque<Reply>>,
    sent: Mutex<Vec<CompletionRequest>>,
}

impl Scripted {
    pub(super) fn new(replies: Vec<Reply>) -> Self {
        Self {
            replies: Mutex::new(replies.into()),
            sent: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn sent(&self) -> Vec<CompletionRequest> {
        self.sent.lock().unwrap().clone()
    }
}

#[async_trait]
impl crate::application::ports::CompletionPort for Scripted {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.sent.lock().unwrap().push(request.clone());
        match self.replies.lock().unwrap().pop_front() {
            Some(Reply::Text(text)) => Ok(CompletionResponse::from_text(text)),
            Some(Reply::Counted(text, tokens)) => Ok(CompletionResponse {
                output_tokens: tokens,
                ..CompletionResponse::from_text(text)
            }),
            Some(Reply::Cut(text)) => Ok(CompletionResponse {
                finish_reason: "length".into(),
                ..CompletionResponse::from_text(text)
            }),
            Some(Reply::Outage) | None => Err(AppError::ServiceNotAvailable(
                "the model is not running".into(),
            )),
        }
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl crate::application::ports::ModelCapabilities for Scripted {
    fn model_name(&self) -> &str {
        "scripted-9b"
    }

    fn max_context_tokens(&self) -> usize {
        8_192
    }

    fn enforces(
        &self,
        _schema: &crate::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl crate::application::ports::TokenCounting for Scripted {}

impl crate::application::ports::BackendTelemetry for Scripted {}

impl crate::application::ports::PromptCacheControl for Scripted {}

pub(super) fn checker(llm: &Scripted, policy: CheckPolicy) -> ClaimChecker<'_> {
    ClaimChecker::new(llm, SamplingOverride::deterministic(), 512, policy)
}

fn passages() -> Vec<String> {
    vec!["Passage zero.".into(), "Passage one.".into()]
}

fn answer(verdict: &str) -> Reply {
    Reply::Text(format!(
        r#"{{"verdict": "{verdict}", "reason": "No passage says otherwise."}}"#
    ))
}

fn judged<T: std::fmt::Debug>(judgment: ClassJudgment<T>) -> T {
    match judgment {
        ClassJudgment::Judged(value) => value,
        other => unreachable!("{other:?}"),
    }
}

/// Every message of a request, in order, as one text.
pub(super) fn conversation(request: &CompletionRequest) -> String {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::Message { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(
            "
",
        )
}

/// The system and the user message of a request.
pub(super) fn messages(request: &CompletionRequest) -> (String, String) {
    let content = |wanted: &str| {
        request
            .input()
            .iter()
            .find_map(|item| match item {
                CompletionInput::Message { role, content } if role == wanted => {
                    Some(content.clone())
                }
                _ => None,
            })
            .unwrap_or_default()
    };
    (content("system"), content("user"))
}

#[tokio::test]
async fn a_consistency_check_sends_the_prompt_of_record_and_reads_each_verdict() {
    for (word, expected) in [
        ("consistent", ConsistencyVerdict::Consistent),
        ("contradicted", ConsistencyVerdict::Contradicted),
        ("unfounded_specific", ConsistencyVerdict::UnfoundedSpecific),
    ] {
        let llm = Scripted::new(vec![answer(word)]);
        let outcome = judged(
            checker(&llm, CheckPolicy::Consistency)
                .check_consistency("Errors travel forward.", &passages())
                .await,
        );
        assert_eq!(
            outcome,
            ConsistencyOutcome {
                verdict: expected,
                reason: "No passage says otherwise.".into()
            }
        );
        let sent = llm.sent();
        assert_eq!(sent.len(), 1);
        let (system, user) = messages(&sent[0]);
        assert_eq!(system, CONSISTENCY_SYSTEM);
        assert_eq!(
            user,
            "Source passages:\n[passage-0]\nPassage zero.\n\n[passage-1]\nPassage one.\n\nExplanatory statement: Errors travel forward."
        );
        assert_eq!(sent[0].sampling, Some(SamplingOverride::deterministic()));
        assert_eq!(
            sent[0].schema().map(|schema| schema.as_json()).unwrap()["properties"]["verdict"]
                ["enum"],
            json!(["consistent", "contradicted", "unfounded_specific"])
        );
    }
}

#[tokio::test]
async fn an_unreadable_answer_is_asked_for_once_more_and_then_left_unchecked() {
    let llm = Scripted::new(vec![Reply::Text("not json".into()), answer("consistent")]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Consistency)
            .check_consistency("S.", &passages())
            .await,
    );
    assert_eq!(outcome.verdict, ConsistencyVerdict::Consistent);
    let sent = llm.sent();
    assert_eq!(sent.len(), 2);
    let again = conversation(&sent[1]);
    assert!(again.contains("Your answer could not be read.") && again.contains("not json"));

    let unreadable = || Reply::Text("{}".into());
    let unknown = || answer("maybe");
    let cut = || Reply::Cut(r#"{"verdict": "consistent", "reason": "Fi"#.into());
    for (replies, sends) in [
        (vec![unreadable(), unreadable()], 2),
        (vec![unknown(), unknown()], 2),
        (vec![cut(), cut(), cut()], 3),
    ] {
        let llm = Scripted::new(replies);
        let judgment = checker(&llm, CheckPolicy::Consistency)
            .check_consistency("S.", &passages())
            .await;
        assert!(matches!(judgment, ClassJudgment::Unusable), "{judgment:?}");
        assert_eq!(llm.sent().len(), sends);
    }
}

#[tokio::test]
async fn an_outage_stays_an_error_and_another_policy_makes_no_call() {
    let llm = Scripted::new(vec![Reply::Outage]);
    let judgment = checker(&llm, CheckPolicy::Consistency)
        .check_consistency("S.", &passages())
        .await;
    assert!(matches!(judgment, ClassJudgment::Failed(_)), "{judgment:?}");
    assert_eq!(llm.sent().len(), 1);

    let llm = Scripted::new(vec![answer("consistent")]);
    let wrong = checker(&llm, CheckPolicy::Strict)
        .check_consistency("S.", &passages())
        .await;
    assert!(matches!(wrong, ClassJudgment::Unusable));
    let wrong = checker(&llm, CheckPolicy::Consistency)
        .check_knowledge("S.", None, KnowledgeStopRule::Unanimity)
        .await;
    assert!(matches!(wrong, ClassJudgment::Unusable));
    assert!(llm.sent().is_empty());
}

#[tokio::test]
async fn the_knowledge_judge_asks_three_times_at_temperature_and_keeps_every_sample() {
    let llm = Scripted::new(vec![
        answer("true_common"),
        answer("true_common"),
        answer("needs_source"),
    ]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge(
                "OCR reads pixels into text.",
                None,
                KnowledgeStopRule::Unanimity,
            )
            .await,
    );
    let verdicts: Vec<KnowledgeVerdict> = outcome.samples.iter().map(|s| s.verdict).collect();
    assert_eq!(
        verdicts,
        vec![
            KnowledgeVerdict::TrueCommon,
            KnowledgeVerdict::TrueCommon,
            KnowledgeVerdict::NeedsSource
        ]
    );
    let sent = llm.sent();
    assert_eq!(sent.len(), usize::try_from(KNOWLEDGE_SAMPLES).unwrap());
    for request in &sent {
        let (system, user) = messages(request);
        assert_eq!(system, KNOWLEDGE_SYSTEM);
        assert_eq!(user, "Statement: OCR reads pixels into text.");
        assert_eq!(request.sampling.and_then(|s| s.temperature), Some(0.7));
    }
}

#[tokio::test]
async fn a_knowledge_check_with_a_case_sends_the_case_before_the_statement_and_says_what_it_is() {
    let llm = Scripted::new(vec![
        answer("true_common"),
        answer("true_common"),
        answer("true_common"),
    ]);
    let case = "A rope is cut into a piece of 3 units and a piece of 4 units.";
    judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge(
                "Together the pieces make 7 units.",
                Some(case),
                KnowledgeStopRule::Unanimity,
            )
            .await,
    );
    let sent = llm.sent();
    assert_eq!(sent.len(), usize::try_from(KNOWLEDGE_SAMPLES).unwrap());
    for request in &sent {
        let (system, user) = messages(request);
        assert_eq!(system, format!("{KNOWLEDGE_SYSTEM}{KNOWLEDGE_CASE}"));
        assert_eq!(
            user,
            format!("Case:\n{case}\n\nStatement: Together the pieces make 7 units.")
        );
    }
}

#[tokio::test]
async fn a_sample_that_cannot_be_read_leaves_the_statement_unchecked() {
    let llm = Scripted::new(vec![
        answer("true_common"),
        Reply::Text("{}".into()),
        Reply::Text("{}".into()),
    ]);
    let judgment = checker(&llm, CheckPolicy::Knowledge)
        .check_knowledge(
            "OCR reads pixels into text.",
            None,
            KnowledgeStopRule::Unanimity,
        )
        .await;
    assert!(matches!(judgment, ClassJudgment::Unusable), "{judgment:?}");
    assert_eq!(llm.sent().len(), 3, "no further samples after a bad one");
}

#[tokio::test]
async fn check_knowledge_short_circuits_on_needs_source_and_splits_while_keeping_unanimity() {
    use crate::domain::learning::acceptance::Outcome;

    let llm = Scripted::new(vec![answer("needs_source")]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge(
                "Vendor X caps batches at 50 rows.",
                None,
                KnowledgeStopRule::Unanimity,
            )
            .await,
    );
    assert_eq!(llm.sent().len(), 1);
    assert_eq!(outcome.knowledge_outcome(), Outcome::NeedsSource);
    assert_eq!(outcome.veto_outcome(), Outcome::Stands);

    for (first, second) in [("true_common", "false"), ("false", "true_common")] {
        let llm = Scripted::new(vec![answer(first), answer(second)]);
        let outcome = judged(
            checker(&llm, CheckPolicy::Knowledge)
                .check_knowledge("Split statement.", None, KnowledgeStopRule::Unanimity)
                .await,
        );
        assert_eq!(llm.sent().len(), 2);
        assert_eq!(outcome.knowledge_outcome(), Outcome::NeedsSource);
        assert_eq!(outcome.veto_outcome(), Outcome::Stands);
    }

    let llm = Scripted::new(vec![
        answer("true_common"),
        answer("true_common"),
        answer("true_common"),
    ]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge(
                "HTTP GET retrieves a resource.",
                None,
                KnowledgeStopRule::Unanimity,
            )
            .await,
    );
    assert_eq!(llm.sent().len(), 3);
    assert_eq!(outcome.knowledge_outcome(), Outcome::Stands);

    let llm = Scripted::new(vec![answer("false"), answer("false"), answer("false")]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge(
                "HTTP GET deletes every resource.",
                None,
                KnowledgeStopRule::Unanimity,
            )
            .await,
    );
    assert_eq!(llm.sent().len(), 3);
    assert_eq!(outcome.knowledge_outcome(), Outcome::Refuted);
}

#[tokio::test]
async fn check_knowledge_veto_short_circuits_on_first_non_false_sample() {
    use crate::domain::learning::acceptance::Outcome;

    for first in ["true_common", "needs_source"] {
        let llm = Scripted::new(vec![answer(first)]);
        let outcome = judged(
            checker(&llm, CheckPolicy::Knowledge)
                .check_knowledge("Not false.", None, KnowledgeStopRule::Veto)
                .await,
        );
        assert_eq!(llm.sent().len(), 1);
        assert_eq!(outcome.veto_outcome(), Outcome::Stands);
    }

    let llm = Scripted::new(vec![answer("false"), answer("true_common")]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge("Second sample disagrees.", None, KnowledgeStopRule::Veto)
            .await,
    );
    assert_eq!(llm.sent().len(), 2);
    assert_eq!(outcome.veto_outcome(), Outcome::Stands);

    let llm = Scripted::new(vec![answer("false"), answer("false"), answer("false")]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Knowledge)
            .check_knowledge("All three false.", None, KnowledgeStopRule::Veto)
            .await,
    );
    assert_eq!(llm.sent().len(), 3);
    assert_eq!(outcome.veto_outcome(), Outcome::Refuted);
}

#[test]
fn the_samples_decide_a_pass_a_falsity_veto_and_a_need_for_a_source() {
    use KnowledgeVerdict::{False, NeedsSource, TrueCommon};
    let outcome = |verdicts: [KnowledgeVerdict; 3]| KnowledgeOutcome {
        samples: verdicts
            .into_iter()
            .map(|verdict| KnowledgeSample {
                verdict,
                reason: "Because.".into(),
            })
            .collect(),
    };
    let unanimous = outcome([TrueCommon; 3]);
    assert!(unanimous.is_common() && !unanimous.is_false() && !unanimous.needs_source());

    // A dissent forfeits the pass, and only every sample calling it false vetoes.
    let lone = outcome([TrueCommon, False, TrueCommon]);
    assert!(!lone.is_common() && !lone.is_false());

    let split = outcome([False, TrueCommon, False]);
    assert!(!split.is_false() && !split.is_common());

    let every = outcome([False; 3]);
    assert!(every.is_false() && !every.is_common());

    let doubtful = outcome([TrueCommon, NeedsSource, TrueCommon]);
    assert!(doubtful.needs_source() && !doubtful.is_common() && !doubtful.is_false());

    assert!(!KnowledgeOutcome { samples: vec![] }.is_common());
}

fn samples_of(verdicts: [KnowledgeVerdict; 3]) -> KnowledgeOutcome {
    KnowledgeOutcome {
        samples: verdicts
            .into_iter()
            .map(|verdict| KnowledgeSample {
                verdict,
                reason: "Because.".into(),
            })
            .collect(),
    }
}

#[test]
fn every_mix_of_three_samples_has_the_outcome_a_common_statement_and_a_veto_give_it() {
    use KnowledgeVerdict::{False, NeedsSource as Needs, TrueCommon as Common};
    use Outcome::{NeedsSource as Source, Refuted, Stands};
    let rows = [
        ([Common, Common, Common], Stands, Stands),
        ([Common, Common, Needs], Source, Stands),
        ([Common, Common, False], Source, Stands),
        ([Common, Needs, Needs], Source, Stands),
        ([Common, Needs, False], Source, Stands),
        ([Common, False, False], Source, Stands),
        ([Needs, Needs, Needs], Source, Stands),
        ([Needs, Needs, False], Source, Stands),
        ([Needs, False, False], Source, Stands),
        ([False, False, False], Refuted, Refuted),
    ];
    for (verdicts, knowledge, veto) in rows {
        let samples = samples_of(verdicts);
        assert_eq!(samples.knowledge_outcome(), knowledge, "{verdicts:?}");
        assert_eq!(samples.veto_outcome(), veto, "{verdicts:?}");
    }
}

#[test]
fn no_samples_never_pass_a_statement_and_never_veto_it() {
    let none = KnowledgeOutcome { samples: vec![] };
    assert_eq!(none.knowledge_outcome(), Outcome::NeedsSource);
    assert_eq!(none.veto_outcome(), Outcome::Stands);
}

#[test]
fn each_consistency_verdict_has_its_outcome() {
    for (verdict, expected) in [
        (ConsistencyVerdict::Consistent, Outcome::Stands),
        (ConsistencyVerdict::Contradicted, Outcome::Refuted),
        (ConsistencyVerdict::UnfoundedSpecific, Outcome::NeedsSource),
    ] {
        let outcome = ConsistencyOutcome {
            verdict,
            reason: "Because.".into(),
        };
        assert_eq!(outcome.outcome(), expected, "{verdict:?}");
    }
}

#[test]
fn a_consistency_check_fits_the_window_only_beside_its_answer() {
    let llm = Scripted::new(vec![]);
    let checker = checker(&llm, CheckPolicy::Consistency);
    assert!(checker.consistency_fits("S.", &passages()));
    assert!(!checker.consistency_fits("S.", &["word ".repeat(40_000)]));
}

#[test]
fn the_consistency_and_knowledge_judges_are_told_what_the_lesson_s_own_figures_are() {
    let own_figures = "The lesson's own figures are the quantities its own example, scenario or exercise sets, and the results calculated from them.";
    assert!(
        CONSISTENCY_SYSTEM.contains(own_figures),
        "{CONSISTENCY_SYSTEM}"
    );
    assert!(KNOWLEDGE_SYSTEM.contains(own_figures), "{KNOWLEDGE_SYSTEM}");
}

#[tokio::test]
async fn a_reason_past_600_characters_is_kept_whole() {
    let reason = "No passage says otherwise. ".repeat(30).trim().to_string();
    assert!(reason.chars().count() > 600);
    let llm = Scripted::new(vec![Reply::Text(
        json!({"verdict": "consistent", "reason": reason}).to_string(),
    )]);
    let outcome = judged(
        checker(&llm, CheckPolicy::Consistency)
            .check_consistency("OCR reads pixels into text.", &passages())
            .await,
    );
    assert_eq!(outcome.reason, reason);
}

#[test]
fn the_class_contracts_read_what_they_render() {
    for verdict in [
        ConsistencyVerdict::Consistent,
        ConsistencyVerdict::Contradicted,
        ConsistencyVerdict::UnfoundedSpecific,
    ] {
        assert_round_trip::<Consistency>(&ConsistencyOutcome {
            verdict,
            reason: "A figure no passage gives.".into(),
        });
    }
    for verdict in [
        KnowledgeVerdict::TrueCommon,
        KnowledgeVerdict::False,
        KnowledgeVerdict::NeedsSource,
    ] {
        assert_round_trip::<Knowledge>(&KnowledgeSample {
            verdict,
            reason: "A textbook would cite it.".into(),
        });
    }
}

#[tokio::test]
async fn verdict_schema_orders_reason_before_verdict_and_uses_1024_token_budget() {
    let llm = Scripted::new(vec![Reply::Text(
        json!({"reason": "Matches passages.", "verdict": "consistent"}).to_string(),
    )]);
    let _ = ClaimChecker::for_policy(
        &llm,
        SamplingOverride::deterministic(),
        CheckPolicy::Consistency,
    )
    .check_consistency("OCR reads pixels into text.", &passages())
    .await;
    let sent = llm.sent();
    let req = &sent[0];
    assert_eq!(req.max_output_tokens(), Some(VERDICT_ANSWER_TOKENS));
    assert_eq!(VERDICT_ANSWER_TOKENS, 1024);
    let schema = req.schema().unwrap().as_json();
    let keys: Vec<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["reason", "verdict"]);
    assert!(keys[0] < keys[1]);
}
