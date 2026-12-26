//! What a scripted model that knows exactly some facts answers every judge.
use super::*;
use crate::application::ports::llm_port::CompletionResponse;
use crate::application::services::model_contract::test_support::{Reply, ScriptedModel, Sent};
use crate::shared::text::segmentation::flowed_sentences;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
enum Fact {
    Stated { quote: String },
    Contradicted { quote: String },
    Unsupported,
    Common,
    Parts(Vec<BridgePart>),
}

/// Statement text to what is true of it, for every judge to answer from.
#[derive(Debug, Clone, Default)]
pub struct Truth {
    facts: HashMap<String, Fact>,
}

impl Truth {
    /// A passage states `statement`; `quote` is the words in it that do.
    pub fn stated(self, statement: &str, passage: &str, quote: &str) -> Self {
        let quote = quoted(passage, quote);
        self.with(statement, Fact::Stated { quote })
    }

    /// A passage states the opposite of `statement`, in the words of `quote`.
    pub fn contradicted(self, statement: &str, passage: &str, quote: &str) -> Self {
        let quote = quoted(passage, quote);
        self.with(statement, Fact::Contradicted { quote })
    }

    /// No passage states `statement`, and it needs a source.
    pub fn unsupported(self, statement: &str) -> Self {
        self.with(statement, Fact::Unsupported)
    }

    /// `statement` is general knowledge no passage needs to state.
    pub fn common(self, statement: &str) -> Self {
        self.with(statement, Fact::Common)
    }

    /// The judge's part-wise reading of `statement`, as given.
    pub fn parts(self, statement: &str, parts: Vec<BridgePart>) -> Self {
        self.with(statement, Fact::Parts(parts))
    }

    fn with(mut self, statement: &str, fact: Fact) -> Self {
        let before = self.facts.insert(statement.to_owned(), fact);
        assert!(before.is_none(), "{statement:?} is in the truth twice");
        self
    }

    fn fact(&self, statement: &str) -> std::result::Result<&Fact, String> {
        self.facts
            .get(statement)
            .ok_or_else(|| format!("the statement is not in the truth: {statement}"))
    }
}

fn quoted(passage: &str, quote: &str) -> String {
    assert!(
        quote_in(passage, quote).is_some(),
        "the quote {quote:?} is not in its passage {passage:?}"
    );
    quote.to_owned()
}

impl Fact {
    /// The parts a judge shown `shown` finds in `statement`: a fact is stated
    /// or contradicted only by a shown passage that holds its quote.
    fn read(&self, statement: &str, shown: &[String]) -> Vec<BridgePart> {
        let part = |kind, sentences| {
            vec![BridgePart {
                part: statement.to_owned(),
                kind,
                sentences,
            }]
        };
        let found = |quote: &str| {
            shown
                .iter()
                .position(|passage| quote_in(passage, quote).is_some())
        };
        let sentence_of = |passage: usize, quote: &str| -> Vec<SentenceAt> {
            let Some(text) = shown.get(passage) else {
                return Vec::new();
            };
            let from = same_text::find(text, quote).map_or(0, |(start, _)| start);
            let sentences = flowed_sentences(text);
            sentences
                .iter()
                .find(|(_, end)| *end > from)
                .or(sentences.first())
                .map(|&(start, end)| SentenceAt {
                    passage,
                    start,
                    end,
                })
                .into_iter()
                .collect()
        };
        match self {
            Self::Stated { quote } => found(quote).map_or_else(
                || part(PartKind::SpecificMissing, Vec::new()),
                |at| part(PartKind::Stated, sentence_of(at, quote)),
            ),
            Self::Contradicted { quote } => found(quote).map_or_else(
                || part(PartKind::SpecificMissing, Vec::new()),
                |at| part(PartKind::Contradicted, sentence_of(at, quote)),
            ),
            Self::Unsupported => part(PartKind::SpecificMissing, Vec::new()),
            Self::Common => part(PartKind::Common, Vec::new()),
            Self::Parts(parts) => parts.clone(),
        }
    }

    /// What a model that knows this fact says of it with no passage in front of it.
    fn known(&self) -> KnowledgeVerdict {
        let kinds = |parts: &[BridgePart], wanted: &[PartKind]| {
            parts.iter().any(|part| wanted.contains(&part.kind))
        };
        match self {
            Self::Stated { .. } | Self::Unsupported => KnowledgeVerdict::NeedsSource,
            Self::Contradicted { .. } => KnowledgeVerdict::False,
            Self::Common => KnowledgeVerdict::TrueCommon,
            Self::Parts(parts) if kinds(parts, &[PartKind::Contradicted]) => {
                KnowledgeVerdict::False
            }
            Self::Parts(parts)
                if !parts.is_empty()
                    && parts
                        .iter()
                        .all(|part| matches!(part.kind, PartKind::Common | PartKind::Own)) =>
            {
                KnowledgeVerdict::TrueCommon
            }
            Self::Parts(_) => KnowledgeVerdict::NeedsSource,
        }
    }
}

fn has(parts: &[BridgePart], kind: PartKind) -> bool {
    parts.iter().any(|part| part.kind == kind)
}

fn why(parts: &[BridgePart]) -> &'static str {
    if has(parts, PartKind::Contradicted) {
        "A passage states something incompatible with it."
    } else if has(parts, PartKind::SpecificMissing) {
        "No passage shown gives a specific it needs."
    } else if parts.iter().all(|part| part.kind == PartKind::Stated) {
        "A passage states it."
    } else {
        "Nothing it says is missing, but not all of it is in a passage."
    }
}

/// A page judge's verdict on the parts, and the passage it cites.
fn page(parts: &[BridgePart]) -> (ClaimVerdict, Option<usize>) {
    let passage_of = |part: &BridgePart| part.sentences.first().map(|at| at.passage);
    if let Some(part) = parts
        .iter()
        .find(|part| part.kind == PartKind::Contradicted)
    {
        (ClaimVerdict::Contradicted, passage_of(part))
    } else if !parts.is_empty() && parts.iter().all(|part| part.kind == PartKind::Stated) {
        (ClaimVerdict::Supported, parts.first().and_then(passage_of))
    } else {
        (ClaimVerdict::Unsupported, None)
    }
}

fn answer_check(truth: &Truth, input: &CheckInput) -> Reply<CheckReply> {
    if !input.reasoned {
        return Reply::Miss("a claim check that is not reasoned over located passages".into());
    }
    match truth.fact(&input.claim) {
        Ok(fact) => {
            let parts = fact.read(&input.claim, &input.passages);
            let (verdict, at) = page(&parts);
            Reply::Answer(CheckReply::on(verdict, why(&parts), at))
        }
        Err(what) => Reply::Miss(what),
    }
}

fn answer_batch(truth: &Truth, sent: &Sent) -> Result<CompletionResponse> {
    let mut entries = Vec::new();
    for claim in batch::shown_claims(&sent.request) {
        let fact = truth.fact(&claim.claim).map_err(AppError::InternalError)?;
        let texts: Vec<String> = claim
            .passages
            .iter()
            .map(|(_, text)| text.clone())
            .collect();
        let parts = fact.read(&claim.claim, &texts);
        let (verdict, at) = page(&parts);
        let source = at
            .and_then(|at| claim.passages.get(at))
            .map_or("none", |(id, _)| id.as_str());
        entries.push(serde_json::json!({
            "of": claim.of,
            "reason": why(&parts),
            "source": source,
            "verdict": verdict.as_str(),
        }));
    }
    Ok(CompletionResponse::from_text(
        serde_json::json!({ "entries": entries }).to_string(),
    ))
}

/// The reply a judge shown `input` writes for what the truth holds: the sentence at index `i` of the input is `s{i+1}`.
fn answer_parts(truth: &Truth, input: &PartsInput) -> Reply<serde_json::Value> {
    let statement = &input.statement.0;
    match truth.fact(statement) {
        Ok(fact) => {
            let shown: Vec<String> = input
                .passages
                .iter()
                .map(|passage| passage.text.0.clone())
                .collect();
            let parts = fact.read(statement, &shown);
            let handle = |at: &SentenceAt| {
                input
                    .sentences
                    .value()
                    .iter()
                    .position(|sentence| sentence.at == *at)
                    .map(|index| format!("s{}", index + 1))
            };
            let written: Vec<serde_json::Value> = parts
                .iter()
                .map(|part| {
                    serde_json::json!({
                        "words": part.part,
                        "kind": part.kind,
                        "from": part
                            .sentences
                            .iter()
                            .filter_map(&handle)
                            .collect::<Vec<_>>(),
                    })
                })
                .collect();
            Reply::Answer(serde_json::json!({
                "parts": written,
                "reason": why(&parts),
            }))
        }
        Err(what) => Reply::Miss(what),
    }
}

fn answer_consistency(truth: &Truth, input: &ConsistencyInput) -> Reply<ConsistencyOutcome> {
    match truth.fact(&input.statement) {
        Ok(fact) => {
            let parts = fact.read(&input.statement, &input.passages);
            let verdict = if has(&parts, PartKind::Contradicted) {
                ConsistencyVerdict::Contradicted
            } else if has(&parts, PartKind::SpecificMissing) {
                ConsistencyVerdict::UnfoundedSpecific
            } else {
                ConsistencyVerdict::Consistent
            };
            Reply::Answer(ConsistencyOutcome {
                verdict,
                reason: why(&parts).to_owned(),
            })
        }
        Err(what) => Reply::Miss(what),
    }
}

fn answer_knowledge(truth: &Truth, input: &KnowledgeInput) -> Reply<KnowledgeSample> {
    match truth.fact(&input.statement) {
        Ok(fact) => {
            let verdict = fact.known();
            let reason = match verdict {
                KnowledgeVerdict::TrueCommon => "Standard knowledge of the field.",
                KnowledgeVerdict::False => "It is wrong as general knowledge.",
                KnowledgeVerdict::NeedsSource => "A textbook would cite a source for it.",
            };
            Reply::Answer(KnowledgeSample {
                verdict,
                reason: reason.to_owned(),
            })
        }
        Err(what) => Reply::Miss(what),
    }
}

impl ScriptedModel {
    /// A model that answers every judge from `truth`; a statement it does not hold is a miss.
    pub fn judging(truth: Truth) -> Self {
        let truth = Arc::new(truth);
        let (check, batch, parts, consistency, knowledge) = (
            Arc::clone(&truth),
            Arc::clone(&truth),
            Arc::clone(&truth),
            Arc::clone(&truth),
            truth,
        );
        Self::new()
            .on_nth::<ClaimCheck>(move |input, _| answer_check(&check, input))
            .on_request::<ClaimBatch>(move |sent, _| {
                let answer = answer_batch(&batch, sent);
                Box::pin(async move { answer })
            })
            .on_nth::<ClaimParts>(move |input, _| answer_parts(&parts, input))
            .on_nth::<Consistency>(move |input, _| answer_consistency(&consistency, input))
            .on_nth::<Knowledge>(move |input, _| answer_knowledge(&knowledge, input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::learning::acceptance::KNOWLEDGE_SAMPLES;

    const LEXER: &str = "Quillet is a lexer shipped with the toolchain.";
    const NEVER_PARSES: &str = "Quillet never parses; it only lexes.";
    const STATED: &str = "Quillet is a lexer.";
    const CONTRADICTED: &str = "Quillet is a parser.";
    const UNSUPPORTED: &str = "Quillet lexes four languages.";
    const COMMON: &str = "A lexer turns text into tokens.";
    const PARTS: &str = "Quillet is a lexer and tokenizes.";

    fn truth() -> Truth {
        Truth::default()
            .stated(STATED, LEXER, "a lexer shipped with the toolchain")
            .contradicted(CONTRADICTED, NEVER_PARSES, "it only lexes")
            .unsupported(UNSUPPORTED)
            .common(COMMON)
            .parts(
                PARTS,
                vec![
                    BridgePart {
                        part: "Quillet is a lexer".into(),
                        kind: PartKind::Stated,
                        sentences: vec![SentenceAt {
                            passage: 0,
                            start: 0,
                            end: LEXER.len(),
                        }],
                    },
                    BridgePart {
                        part: "tokenizes".into(),
                        kind: PartKind::Common,
                        sentences: Vec::new(),
                    },
                ],
            )
    }

    fn shown() -> Vec<String> {
        vec![LEXER.into(), NEVER_PARSES.into()]
    }

    fn passage(text: &str) -> ShownPassage {
        ShownPassage {
            label: String::new(),
            text: text.into(),
        }
    }

    fn shown_passages() -> Vec<ShownPassage> {
        vec![
            ShownPassage {
                label: "From \"The Quillet Guide\"".into(),
                text: LEXER.into(),
            },
            ShownPassage {
                label: "From \"Quillet notes\"".into(),
                text: NEVER_PARSES.into(),
            },
        ]
    }

    fn checker(model: &ScriptedModel, policy: CheckPolicy) -> ClaimChecker<'_> {
        ClaimChecker::for_policy(model, SamplingOverride::deterministic(), policy)
    }

    fn judged<T: std::fmt::Debug>(judgment: Judgment<T>) -> T {
        match judgment {
            Judgment::Judged(value) => value,
            other => panic!("not judged: {other:?}"),
        }
    }

    async fn bridged(
        model: &ScriptedModel,
        statement: &str,
        shown: &[ShownPassage],
    ) -> Vec<BridgePart> {
        let answered = checker(model, CheckPolicy::Bridge)
            .check_bridge(statement, shown)
            .await;
        judged(answered.judgments).parts
    }

    #[tokio::test]
    async fn an_enforcing_backend_is_asked_for_at_least_one_part() {
        let model = ScriptedModel::judging(truth()).enforcing();
        bridged(&model, PARTS, &shown_passages()).await;

        let sent = model.sent();
        let schema = sent[0].request.schema().unwrap().as_json();
        assert_eq!(schema["properties"]["parts"]["minItems"], 1, "{schema}");
    }

    #[tokio::test]
    async fn the_part_wise_judge_reads_every_kind_of_fact() {
        let model = ScriptedModel::judging(truth());
        let kinds = |parts: Vec<BridgePart>| -> Vec<(PartKind, Option<usize>)> {
            parts
                .iter()
                .map(|part| (part.kind, part.sentences.first().map(|at| at.passage)))
                .collect()
        };
        let cases = [
            (STATED, vec![(PartKind::Stated, Some(0))]),
            (CONTRADICTED, vec![(PartKind::Contradicted, Some(1))]),
            (UNSUPPORTED, vec![(PartKind::SpecificMissing, None)]),
            (COMMON, vec![(PartKind::Common, None)]),
            (
                PARTS,
                vec![(PartKind::Stated, Some(0)), (PartKind::Common, None)],
            ),
        ];
        for (statement, expected) in cases {
            let parts = bridged(&model, statement, &shown_passages()).await;
            assert_eq!(kinds(parts), expected, "{statement}");
        }
        let unshown = bridged(&model, STATED, &[passage(NEVER_PARSES)]).await;
        assert_eq!(kinds(unshown), [(PartKind::SpecificMissing, None)]);
    }

    #[tokio::test]
    async fn the_page_judge_reads_every_kind_of_fact() {
        let model = ScriptedModel::judging(truth());
        let strict = checker(&model, CheckPolicy::Strict);
        let cases = [
            (STATED, ClaimVerdict::Supported, Some(LEXER)),
            (CONTRADICTED, ClaimVerdict::Contradicted, Some(NEVER_PARSES)),
            (UNSUPPORTED, ClaimVerdict::Unsupported, None),
            (COMMON, ClaimVerdict::Unsupported, None),
            (PARTS, ClaimVerdict::Unsupported, None),
        ];
        for (statement, verdict, quote) in cases {
            let outcome = judged(
                strict
                    .check_passages_without_deadline(statement, &shown())
                    .await,
            );
            assert_eq!(outcome.verdict, verdict, "{statement}");
            assert_eq!(outcome.quote.as_deref(), quote, "{statement}");
        }
        let unshown = strict
            .check_passages_without_deadline(STATED, &[NEVER_PARSES.into()])
            .await;
        assert_eq!(judged(unshown).verdict, ClaimVerdict::Unsupported);
    }

    #[tokio::test]
    async fn a_batch_judges_each_claim_on_its_own_passages() {
        let model = ScriptedModel::judging(truth());
        let claim = |claim: &str, passages: &[&str]| LocatedClaim {
            claim: claim.into(),
            passages: passages.iter().map(|text| (*text).to_owned()).collect(),
        };
        let claims = [
            claim(STATED, &[LEXER]),
            claim(CONTRADICTED, &[LEXER, NEVER_PARSES]),
            claim(UNSUPPORTED, &[LEXER]),
            claim(STATED, &[NEVER_PARSES]),
        ];
        let answered = checker(&model, CheckPolicy::Strict)
            .check_batch_without_deadline(&claims, &|_| Ok(()), &|_| Ok(()))
            .await
            .unwrap();
        let verdicts: Vec<_> = answered
            .judgments
            .into_iter()
            .map(|judgment| judged(judgment).verdict)
            .collect();
        assert_eq!(
            verdicts,
            [
                ClaimVerdict::Supported,
                ClaimVerdict::Contradicted,
                ClaimVerdict::Unsupported,
                ClaimVerdict::Unsupported,
            ]
        );
    }

    #[tokio::test]
    async fn the_consistency_judge_reads_every_kind_of_fact() {
        let model = ScriptedModel::judging(truth());
        let consistency = checker(&model, CheckPolicy::Consistency);
        let cases = [
            (STATED, ConsistencyVerdict::Consistent),
            (CONTRADICTED, ConsistencyVerdict::Contradicted),
            (UNSUPPORTED, ConsistencyVerdict::UnfoundedSpecific),
            (COMMON, ConsistencyVerdict::Consistent),
            (PARTS, ConsistencyVerdict::Consistent),
        ];
        for (statement, verdict) in cases {
            let outcome = judged(consistency.check_consistency(statement, &shown()).await);
            assert_eq!(outcome.verdict, verdict, "{statement}");
        }
        let unshown = consistency
            .check_consistency(STATED, &[NEVER_PARSES.into()])
            .await;
        assert_eq!(
            judged(unshown).verdict,
            ConsistencyVerdict::UnfoundedSpecific
        );
    }

    #[tokio::test]
    async fn the_knowledge_judge_reads_every_kind_of_fact() {
        let model = ScriptedModel::judging(truth());
        let knowledge = checker(&model, CheckPolicy::Knowledge);
        let cases = [
            (STATED, KnowledgeVerdict::NeedsSource),
            (CONTRADICTED, KnowledgeVerdict::False),
            (UNSUPPORTED, KnowledgeVerdict::NeedsSource),
            (COMMON, KnowledgeVerdict::TrueCommon),
            (PARTS, KnowledgeVerdict::NeedsSource),
        ];
        for (statement, verdict) in cases {
            let outcome = judged(
                knowledge
                    .check_knowledge(statement, None, KnowledgeStopRule::Unanimity)
                    .await,
            );
            let expected_samples = if verdict == KnowledgeVerdict::NeedsSource {
                1
            } else {
                KNOWLEDGE_SAMPLES as usize
            };
            assert_eq!(outcome.samples.len(), expected_samples);
            assert!(
                outcome
                    .samples
                    .iter()
                    .all(|sample| sample.verdict == verdict),
                "{statement}"
            );
        }
        let with_case = knowledge
            .check_knowledge(COMMON, Some("A worked case."), KnowledgeStopRule::Unanimity)
            .await;
        assert!(judged(with_case).is_common());
    }

    #[tokio::test]
    async fn a_strict_check_of_one_evidence_text_is_the_located_form_over_one_passage() {
        let model = ScriptedModel::judging(truth());
        let evidence = ClaimEvidence {
            text: LEXER.into(),
            quote: None,
        };
        let outcome = judged(
            checker(&model, CheckPolicy::Strict)
                .check(STATED, &evidence)
                .await,
        );
        assert_eq!(outcome.verdict, ClaimVerdict::Supported);
        assert_eq!(outcome.quote.as_deref(), Some(LEXER));
        let inputs = model.inputs::<ClaimCheck>();
        assert_eq!(inputs.len(), 1);
        assert!(inputs[0].located && inputs[0].reasoned);
        assert_eq!(inputs[0].passages, vec![LEXER.to_owned()]);
    }

    fn assert_snapshot<C: Contract>(model: &ScriptedModel, name: &str) {
        let requests = model
            .sent()
            .into_iter()
            .filter(|sent| sent.call.id == C::ID)
            .map(|sent| sent.request)
            .collect::<Vec<_>>();
        crate::application::services::model_contract::test_support::snapshot::assert_requests(
            env!("CARGO_MANIFEST_DIR"),
            name,
            &requests,
        );
    }

    #[tokio::test]
    async fn prompt_snapshot_claim_check() {
        let model = ScriptedModel::judging(truth());
        let outcome = checker(&model, CheckPolicy::Strict)
            .check_passages_without_deadline(STATED, &shown())
            .await;
        assert_eq!(judged(outcome).verdict, ClaimVerdict::Supported);
        assert_snapshot::<ClaimCheck>(&model, "claim-check");
    }

    #[tokio::test]
    async fn prompt_snapshot_claim_batch() {
        let model = ScriptedModel::judging(truth());
        let claim = |claim: &str, passages: &[&str]| LocatedClaim {
            claim: claim.into(),
            passages: passages.iter().map(|text| (*text).to_owned()).collect(),
        };
        let claims = [
            claim(STATED, &[LEXER]),
            claim(CONTRADICTED, &[LEXER, NEVER_PARSES]),
        ];
        let answered = checker(&model, CheckPolicy::Strict)
            .check_batch_without_deadline(&claims, &|_| Ok(()), &|_| Ok(()))
            .await
            .unwrap();
        assert_eq!(answered.judgments.len(), 2);
        assert_snapshot::<ClaimBatch>(&model, "claim-batch");
    }

    #[tokio::test]
    async fn prompt_snapshot_claim_parts() {
        let model = ScriptedModel::judging(truth());
        let parts = bridged(&model, PARTS, &shown_passages()).await;
        assert_eq!(parts.len(), 2);
        assert_snapshot::<ClaimParts>(&model, "claim-parts");
    }

    #[tokio::test]
    async fn prompt_snapshot_consistency() {
        let model = ScriptedModel::judging(truth());
        let outcome = checker(&model, CheckPolicy::Consistency)
            .check_consistency(STATED, &shown())
            .await;
        assert_eq!(judged(outcome).verdict, ConsistencyVerdict::Consistent);
        assert_snapshot::<Consistency>(&model, "consistency");
    }

    #[tokio::test]
    async fn prompt_snapshot_knowledge() {
        let model = ScriptedModel::judging(truth());
        let outcome = checker(&model, CheckPolicy::Knowledge)
            .check_knowledge(COMMON, Some("A worked case."), KnowledgeStopRule::Unanimity)
            .await;
        assert!(judged(outcome).is_common());
        assert_snapshot::<Knowledge>(&model, "knowledge");
    }

    #[tokio::test]
    #[should_panic(expected = "nothing answers")]
    async fn a_statement_outside_the_truth_fails_the_test() {
        let model = ScriptedModel::judging(truth());
        let answered = checker(&model, CheckPolicy::Bridge)
            .check_bridge("Nobody said this.", &shown_passages())
            .await;
        assert!(matches!(answered.judgments, Judgment::Failed(_)));
    }

    #[test]
    #[should_panic(expected = "is not in its passage")]
    fn a_quote_the_passage_does_not_hold_is_refused() {
        let _ = Truth::default().stated(STATED, LEXER, "a parser");
    }
}
