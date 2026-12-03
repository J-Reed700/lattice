use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use super::test_support::{reply, source};
use super::*;
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::application::services::model_contract::CORRECTION_LEAD;
use lattice_core::shared::error::Result;

fn verify_response_grounding_summary(text: &str, sources: &[SourceDto]) -> GroundingReport {
    super::verify_response_grounding_summary(&reply(text, sources), sources)
}

#[async_trait]
trait VerifyText {
    async fn verify_text(&self, text: &str, sources: &[SourceDto]) -> GroundingReport;
}

#[async_trait]
impl VerifyText for GroundingVerifier {
    async fn verify_text(&self, text: &str, sources: &[SourceDto]) -> GroundingReport {
        self.verify(&reply(text, sources), sources).await
    }
}

/// Replies with a scripted body, after an optional delay, counting calls.
struct ScriptedLlm {
    replies: Vec<String>,
    delay: Duration,
    calls: AtomicUsize,
    logprobs: Option<Vec<(String, f32)>>,
    /// The last message of each request, in the order the requests came.
    last_messages: std::sync::Mutex<Vec<String>>,
}

impl ScriptedLlm {
    fn new(replies: Vec<&str>) -> Self {
        Self {
            replies: replies.into_iter().map(str::to_string).collect(),
            delay: Duration::ZERO,
            calls: AtomicUsize::new(0),
            logprobs: None,
            last_messages: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_messages(&self) -> Vec<String> {
        self.last_messages
            .lock()
            .map(|sent| sent.clone())
            .unwrap_or_default()
    }

    fn with_logprobs(mut self, logprobs: Vec<(String, f32)>) -> Self {
        self.logprobs = Some(logprobs);
        self
    }
}

#[async_trait]
impl LLMPort for ScriptedLlm {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut sent) = self.last_messages.lock() {
            sent.push(match request.input().last() {
                Some(CompletionInput::Message { content, .. }) => content.clone(),
                _ => String::new(),
            });
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        Ok(CompletionResponse {
            text: self
                .replies
                .get(call)
                .or_else(|| self.replies.last())
                .cloned()
                .unwrap_or_default(),
            first_token_logprobs: self.logprobs.clone(),
            ..Default::default()
        })
    }

    fn model_name(&self) -> &str {
        "scripted-judge"
    }

    fn max_context_tokens(&self) -> usize {
        8192
    }

    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

const CONTRADICTION_SOURCE: &str =
    "Across both seasons, salicylic acid treatment reduced measured cold tolerance in \
         blueberry plants by 12 percent relative to untreated controls.";

const EXPLAINED_CONTRADICTION: &str =
    "contradicted\nReason: The claim says improved; the source says reduced.\nSource quote: Across both seasons, salicylic acid treatment reduced measured cold tolerance in blueberry plants by 12 percent relative to untreated controls.";

/// Lexically indistinguishable from the source: same vocabulary, opposite claim.
const CONTRADICTING_RESPONSE: &str =
    "Salicylic acid treatment improved measured cold tolerance in blueberry plants by 12 \
         percent relative to untreated controls [s1].";

#[test]
fn lexical_only_summary_keeps_the_legacy_shape() {
    let report = verify_response_grounding_summary(
        "Blueberry plants showed improved cold tolerance after salicylic acid treatment [s1].",
        &[source(
            "Salicylic acid treatment improved cold tolerance in blueberry plants during low temperature stress.",
        )],
    );

    assert_eq!(report.claims_evaluated, 1);
    assert_eq!(report.unsupported_count(), 0);
    assert_eq!(report.supported_claim_notes.len(), 1);
    assert_eq!(report.claims.len(), 1);
    assert_eq!(report.claims[0].method, VerificationMethod::Lexical);
    assert!(!report.judge_used);
}

#[test]
fn unsupported_claim_is_still_reported_without_a_judge() {
    let report = verify_response_grounding_summary(
        "Blueberry plants tripled yield after lunar-cycle irrigation [s1].",
        &[source(
            "The study measured antioxidant enzyme response under low-temperature stress.",
        )],
    );

    assert_eq!(report.claims_evaluated, 1);
    assert_eq!(report.unsupported_count(), 1);
    assert!(report.supported_claim_notes.is_empty());
}

#[test]
fn unsupported_claim_note_keeps_full_sentence() {
    let report = verify_response_grounding_summary(
        "The same epigenetic shifts are linked to altered expression of genes that control meristem activity, suggesting a mechanistic link between methylation dynamics and developmental transitions [s1][s2].",
        &[source("The study discusses WOX family structure and stress response without this meristem claim.")],
    );

    assert_eq!(report.unsupported_count(), 1);
    assert!(report.unsupported_claims[0].contains(
        "The same epigenetic shifts are linked to altered expression of genes that control meristem activity"
    ));
    assert!(!report.unsupported_claims[0].contains("developmental tr..."));
}

#[tokio::test]
async fn judge_overturns_a_lexically_supported_contradiction() {
    let sources = vec![source(CONTRADICTION_SOURCE)];

    let lexical = verify_response_grounding_summary(CONTRADICTING_RESPONSE, &sources);
    assert_eq!(
        lexical.supported_claims, 1,
        "the pre-filter cannot see the inversion"
    );

    let llm = Arc::new(ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]));
    let report = GroundingVerifier::new(Some(llm))
        .verify_text(CONTRADICTING_RESPONSE, &sources)
        .await;

    assert_eq!(report.claims_evaluated, 1);
    assert_eq!(report.supported_claims, 0);
    assert_eq!(report.contradicted_count(), 1);
    assert_eq!(report.unsupported_count(), 1, "contradictions stay flagged");
    assert_eq!(report.claims[0].method, VerificationMethod::Judge);
    // The quote is the page's own sentence, not one the model wrote.
    assert!(report.claims[0]
        .evidence_quote
        .as_deref()
        .unwrap()
        .contains("reduced measured cold tolerance in blueberry plants by 12 percent"));
    assert!(report.judge_used);
}

/// Opt-in: sends only synthetic claims through the production model adapter
/// and grounding verifier. No library documents or conversation state used.
#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and a reachable model"]
async fn live_grounding_adversarial_regressions() {
    use crate::features::llm::llama_cpp::LlamaCppLlm;
    let config = crate::tests::live_llama_cpp::settings().unwrap();
    let header = crate::tests::live_llama_cpp::header(&config.llama_cpp.auth_header_name).unwrap();
    let llm = LlamaCppLlm::new(&config, header).unwrap().into_port().await;
    let verifier = GroundingVerifier::new(Some(llm));
    let evidence =
        source("The design workspace retains hourly file versions for 14 days before expiration.");
    for (name, answer, expected, judged) in [
        ("supported", "The design workspace retains hourly file versions for 14 days before expiration [s1].", ClaimVerdict::Supported, true),
        ("wrong_number", "The design workspace retains hourly file versions for 30 days before expiration [s1].", ClaimVerdict::Contradicted, true),
        ("negation", "The design workspace does not retain hourly file versions for 14 days before expiration [s1].", ClaimVerdict::Contradicted, true),
        ("invented_citation", "The design workspace retains hourly file versions for 14 days before expiration [s99].", ClaimVerdict::Unsupported, false),
    ] {
        let report = verifier.verify_text(answer, std::slice::from_ref(&evidence)).await;
        println!("{name}: {}", report.metadata_json());
        assert_eq!(report.claims_evaluated, 1, "{name}");
        assert_eq!(report.claims[0].verdict, expected, "{name}");
        assert_eq!(report.judge_used, judged, "{name}: a fallback is not a semantic judgment");
    }
}

#[tokio::test]
async fn invalid_citation_is_not_rescued_by_the_judge() {
    let llm = Arc::new(ScriptedLlm::new(vec!["supported"]));
    let response = CONTRADICTING_RESPONSE.replace("[s1]", "[s99]");
    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(&response, &[source(CONTRADICTION_SOURCE)])
        .await;
    assert_eq!(report.supported_claims, 0);
    assert_eq!(llm.call_count(), 0);
}

#[tokio::test]
async fn garbage_judge_output_does_not_certify_an_unresolved_claim() {
    let sources = vec![source(CONTRADICTION_SOURCE)];
    let llm = Arc::new(ScriptedLlm::new(vec!["I cannot judge these claims."]));

    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(CONTRADICTING_RESPONSE, &sources)
        .await;

    // The reply holds no verdict: refused once, asked again once.
    assert_eq!(llm.call_count(), 2);
    assert!(llm.last_messages()[1].starts_with(CORRECTION_LEAD));
    assert_eq!(report.supported_claims, 0);
    // Not checked is not "not found": the claim is neither certified by
    // overlap nor reported as missing from its source.
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unverified);
    assert_eq!(
        report.claims[0].unverified_reason,
        Some(UnverifiedReason::JudgeFailed)
    );
    assert_eq!(report.unsupported_count(), 0);
    assert_eq!(report.claims[0].method, VerificationMethod::Lexical);
    assert!(!report.judge_used);
}

#[tokio::test]
async fn a_low_confidence_negative_is_not_presented_as_a_contradiction() {
    let llm = Arc::new(
        ScriptedLlm::new(vec![
            "contradicted\nReason: The claim says improved; the source says reduced.\nSource quote: Across both seasons, salicylic acid treatment reduced measured cold tolerance in blueberry plants by 12 percent relative to untreated controls.",
        ])
        .with_logprobs(vec![
            ("contradicted".into(), (0.46f32).ln()),
            ("supported".into(), (0.40f32).ln()),
            ("unsupported".into(), (0.14f32).ln()),
        ]),
    );
    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(CONTRADICTING_RESPONSE, &[source(CONTRADICTION_SOURCE)])
        .await;

    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unverified);
    assert_eq!(
        report.claims[0].unverified_reason,
        Some(UnverifiedReason::LowConfidence)
    );
    assert_eq!(report.claims[0].method, VerificationMethod::Judge);
    assert_eq!(report.contradicted_count(), 0);
    assert!(report.claims[0].reason.as_deref().unwrap().contains("46%"));
    assert_eq!(report.metadata_json()["verdictCounts"]["unverified"], 1);
}

#[tokio::test]
async fn a_contradiction_quoting_none_of_the_claims_words_is_not_shown_as_one() {
    // From a Tutor turn: the passage stops at "(iii)", the third input it was
    // about to name, and the judge called the claim contradicted on that alone.
    let passage = "LayoutLMv3 is a general-purpose pretrained multimodal Transformer encoder. Its \
                   architecture integrates three input modalities: (i) text embeddings from \
                   OCR-derived word-token sequences, (ii) layout embeddings encoding the 2D \
                   bounding-box positions of these tokens, and (iii)";
    let answer = "LayoutLMv3 fuses three input modalities: OCR-derived word tokens, 2D \
                  bounding-box positions, and the image itself [s1].";
    let llm = Arc::new(ScriptedLlm::new(vec![
        "contradicted\nReason: The source lists the third modality as layout embeddings, not the image.\nSource quote: (iii)",
    ]));
    let report = GroundingVerifier::new(Some(llm))
        .verify_text(answer, &[source(passage)])
        .await;

    assert_eq!(report.contradicted_count(), 0);
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unsupported);
    assert_eq!(report.claims[0].evidence_quote, None);
    assert_eq!(
        report.claims[0].reason.as_deref(),
        Some("The cited passage does not state this.")
    );
}

#[tokio::test]
async fn a_plain_near_verbatim_claim_never_reaches_the_judge() {
    // No digits, no negation, and the passage's own sentence word for word.
    let response = "Salicylic acid treatment improved cold tolerance in blueberry plants during low temperature stress [s1].";
    let sources = vec![source(
        "Salicylic acid treatment improved cold tolerance in blueberry plants during low temperature stress.",
    )];
    let llm = Arc::new(ScriptedLlm::new(vec!["unsupported"]));

    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(response, &sources)
        .await;

    assert_eq!(llm.call_count(), 0, "the judge must not be called");
    assert_eq!(report.supported_claims, 1);
    assert_eq!(report.claims[0].method, VerificationMethod::Lexical);
}

/// `cp-025` from the claim-checker pairs: every content word is in the passage
/// and there is no "not", but overlap alone does not certify it.
#[tokio::test]
async fn a_claim_that_keeps_the_passage_words_and_drops_its_negation_reaches_the_judge() {
    let pair = super::gate_tests::pair("cp-025");
    let llm = Arc::new(ScriptedLlm::new(vec![
        "contradicted\nReason: The passage says a manager cannot grant one.\nSource quote: a manager cannot grant one",
    ]));

    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(
            &super::gate_tests::cited_answer(&pair.claim),
            &[source(&pair.passage)],
        )
        .await;

    assert_eq!(llm.call_count(), 1);
    assert_eq!(report.claims[0].method, VerificationMethod::Judge);
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Contradicted);
    assert_eq!(report.supported_claims, 0);
}

/// A copy of a passage sentence that cut its "Do not" was sent to the
/// judge for that reason alone. If the judge never answers, the shared
/// wording is no evidence either way, so it is not checked rather than
/// supported.
#[tokio::test]
async fn an_unreached_copy_that_cut_a_negation_is_not_checked_rather_than_supported() {
    let pair = super::gate_tests::pair("cp-013");
    let llm = Arc::new(ScriptedLlm::new(vec!["I cannot judge this."]));

    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(
            "Widen the pool on Garnetline to work around a stale lease takeover [s1].",
            &[source(&pair.passage)],
        )
        .await;

    assert_eq!(
        llm.call_count(),
        2,
        "the copy was escalated, and its unreadable reply corrected once"
    );
    assert!(llm.last_messages()[1].starts_with(CORRECTION_LEAD));
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unverified);
    assert_eq!(
        report.claims[0].unverified_reason,
        Some(UnverifiedReason::JudgeFailed)
    );
    assert_eq!(report.supported_claims, 0);
}

/// A judge over `llm`, behind a scheduler with `slots` slots: how many
/// claims run side by side is the backend's decision, not the judge's.
fn scheduled_judge(llm: Arc<ScriptedLlm>, slots: usize) -> ClaimJudge {
    use crate::features::llm::fitting::PortBackend;
    use crate::features::llm::scheduler::{BackendCapacity, InferenceScheduler, ScheduledLlm};
    let scheduler = Arc::new(InferenceScheduler::new(
        "judge-test",
        BackendCapacity::concurrent(slots),
    ));
    ClaimJudge::new(
        Arc::new(ScheduledLlm::new(Arc::new(PortBackend(llm)), scheduler)) as Arc<dyn LLMPort>,
    )
}

/// A slow judge is not a failed one: three two-minute calls in a row are all
/// judged, and none is left unverified for want of time.
#[tokio::test(start_paused = true)]
async fn a_slow_judge_still_judges_every_claim() {
    let response = "Yields rose by 42 percent in treated plots [s1].\n\
                        Frost damage fell by 18 percent in treated plots [s1].\n\
                        Harvest weight increased by 7 percent in treated plots [s1].";
    let sources = vec![source(
        "Treated plots recorded changes in yields, frost damage, and harvest weight across the trial.",
    )];

    let llm = Arc::new(
        ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]).with_delay(Duration::from_secs(120)),
    );
    let verifier = GroundingVerifier {
        judge: Some(scheduled_judge(Arc::clone(&llm), 1)),
        cited_only: false,
        without_session_talk: false,
    };

    let started = tokio::time::Instant::now();
    let report = verifier.verify_text(response, &sources).await;

    assert!(
        started.elapsed() >= Duration::from_secs(360),
        "the calls ran in a row"
    );
    assert_eq!(llm.call_count(), 3);
    assert_eq!(report.claims_evaluated, 3);
    for claim in &report.claims {
        assert_eq!(claim.method, VerificationMethod::Judge);
        assert_ne!(claim.verdict, ClaimVerdict::Unverified);
        assert_eq!(claim.unverified_reason, None);
    }
    assert_eq!(report.metadata_json()["verdictCounts"]["unverified"], 0);
}

/// The same three claims and a backend with room for them: judged side by
/// side rather than in a row.
#[tokio::test]
async fn concurrent_calls_judge_claims_side_by_side() {
    let response = "Yields rose by 42 percent in treated plots [s1].\n\
                        Frost damage fell by 18 percent in treated plots [s1].\n\
                        Harvest weight increased by 7 percent in treated plots [s1].";
    let sources = vec![source(
        "Treated plots recorded changes in yields, frost damage, and harvest weight across the trial.",
    )];

    let llm = Arc::new(
        ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]).with_delay(Duration::from_millis(200)),
    );
    // Four slots: three for the judge, one kept for the user's next turn.
    let verifier = GroundingVerifier {
        judge: Some(scheduled_judge(Arc::clone(&llm), 4)),
        cited_only: false,
        without_session_talk: false,
    };

    let started = std::time::Instant::now();
    let report = verifier.verify_text(response, &sources).await;

    assert_eq!(llm.call_count(), 3);
    assert!(
        report
            .claims
            .iter()
            .all(|claim| claim.method == VerificationMethod::Judge),
        "every claim was judged: {:?}",
        report.claims.iter().map(|c| c.method).collect::<Vec<_>>()
    );
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "three 200ms calls ran side by side, not in a row"
    );
}

#[tokio::test]
async fn without_an_llm_handle_the_verifier_stays_lexical() {
    let sources = vec![source(CONTRADICTION_SOURCE)];
    let report = GroundingVerifier::new(None)
        .verify_text(CONTRADICTING_RESPONSE, &sources)
        .await;

    assert_eq!(report.supported_claims, 1);
    assert!(!report.judge_used);
}

#[tokio::test]
async fn the_judge_can_be_turned_off_explicitly() {
    let sources = vec![source(CONTRADICTION_SOURCE)];
    let llm = Arc::new(ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]));

    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .with_judge_enabled(false)
        .verify_text(CONTRADICTING_RESPONSE, &sources)
        .await;

    assert_eq!(llm.call_count(), 0);
    assert_eq!(report.claims[0].method, VerificationMethod::Lexical);
}

#[tokio::test]
async fn metadata_keeps_the_existing_keys_and_adds_the_new_ones() {
    let sources = vec![source(CONTRADICTION_SOURCE)];
    let llm = Arc::new(ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]));

    let metadata = GroundingVerifier::new(Some(llm))
        .verify_text(CONTRADICTING_RESPONSE, &sources)
        .await
        .metadata_json();

    assert_eq!(metadata["enabled"], true);
    assert_eq!(metadata["claimsEvaluated"], 1);
    assert_eq!(metadata["supportedClaims"], 0);
    assert!(metadata["supportedClaimNotes"].is_array());
    assert_eq!(metadata["unsupportedClaims"].as_array().unwrap().len(), 1);
    assert!(metadata["groundedRatio"].is_number());

    assert_eq!(metadata["contradictedClaims"].as_array().unwrap().len(), 1);
    assert_eq!(metadata["verdictCounts"]["supported"], 0);
    assert_eq!(metadata["verdictCounts"]["contradicted"], 1);
    assert_eq!(metadata["verdictCounts"]["unsupported"], 0);
    assert_eq!(metadata["verdictCounts"]["unverified"], 0);
    assert_eq!(metadata["judgeUsed"], true);

    let verdicts = metadata["claimVerdicts"].as_array().unwrap();
    assert_eq!(verdicts.len(), 1);
    assert_eq!(verdicts[0]["verdict"], "contradicted");
    assert_eq!(verdicts[0]["method"], "judge");
    assert_eq!(verdicts[0]["citationIds"][0], 1);
    assert!(verdicts[0]["evidenceQuote"]
        .as_str()
        .unwrap()
        .contains("reduced measured cold tolerance"));
    // The scripted judge reports no logprobs, so no probability is claimed.
    assert!(verdicts[0]["confidence"].is_null());
}

/// How many claims, notes or citations a reply has is not cut to fit a
/// number: every one reaches the metadata whole.
#[test]
fn metadata_keeps_every_claim_note_and_citation_whole() {
    let claim = |sentence: String, citation_ids: Vec<u32>| ClaimAssessment {
        sentence,
        citation_ids,
        verdict: ClaimVerdict::Unsupported,
        evidence_quote: None,
        method: VerificationMethod::Lexical,
        confidence: None,
        reason: None,
        unverified_reason: None,
    };
    let mut claims: Vec<ClaimAssessment> = (0..25)
        .map(|i| claim(format!("claim {i}"), vec![1]))
        .collect();
    let long = "🙂".repeat(1500);
    claims[0] = claim(long.clone(), (0..40).collect());

    let metadata = GroundingReport::from_assessments(claims, false).metadata_json();

    assert_eq!(metadata["unsupportedClaims"].as_array().unwrap().len(), 25);
    assert_eq!(metadata["claimVerdicts"].as_array().unwrap().len(), 25);
    assert_eq!(metadata["claimsEvaluated"], 25);
    assert_eq!(metadata["verdictCounts"]["unsupported"], 25);
    let first = &metadata["claimVerdicts"][0];
    assert_eq!(first["sentence"], long.as_str());
    let ids: Vec<u64> = first["citationIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_u64().unwrap())
        .collect();
    assert_eq!(ids, (1..=39).collect::<Vec<u64>>());
}

#[test]
fn metadata_keeps_a_reason_past_1000_utf16_units_whole() {
    let reason = "🙂".repeat(900);
    let claims = vec![ClaimAssessment {
        sentence: "A claim.".into(),
        citation_ids: vec![1],
        verdict: ClaimVerdict::Unsupported,
        evidence_quote: None,
        method: VerificationMethod::Lexical,
        confidence: None,
        reason: Some(reason.clone()),
        unverified_reason: None,
    }];

    let metadata = GroundingReport::from_assessments(claims, false).metadata_json();

    assert_eq!(metadata["claimVerdicts"][0]["reason"], reason.as_str());
}

/// A claim the judge never settled is unchecked, not whatever overlap said
/// about it. It went to the judge because overlap could not settle it: these
/// "hardier bushes" and "sturdier stems" are nowhere in a source that only
/// says "cold tolerance", and green on shared words would certify them.
#[tokio::test]
async fn an_unreached_plain_claim_is_not_checked() {
    // Supported on overlap, but not strongly enough to skip the judge.
    let response = "Blueberry growers noticed hardier bushes, better cold tolerance and sturdier stems after salicylic acid treatment [s1].";
    let sources = vec![source(
        "Salicylic acid treatment improved cold tolerance in blueberry plants during low temperature stress.",
    )];
    let llm = Arc::new(ScriptedLlm::new(vec!["I cannot say."]));
    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(response, &sources)
        .await;

    assert_eq!(
        llm.call_count(),
        2,
        "the claim was escalated, and its unreadable reply corrected once"
    );
    assert!(llm.last_messages()[1].starts_with(CORRECTION_LEAD));
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unverified);
    assert_eq!(report.claims[0].method, VerificationMethod::Lexical);
    assert_eq!(
        report.claims[0].unverified_reason,
        Some(UnverifiedReason::JudgeFailed)
    );
}

#[tokio::test]
async fn a_cited_page_with_no_archived_text_is_not_checked_rather_than_missing() {
    let llm = Arc::new(ScriptedLlm::new(vec!["supported"]));
    let report = GroundingVerifier::new(Some(Arc::clone(&llm) as Arc<dyn LLMPort>))
        .verify_text(CONTRADICTING_RESPONSE, &[source("")])
        .await;

    assert_eq!(llm.call_count(), 0);
    assert_eq!(report.claims[0].verdict, ClaimVerdict::Unverified);
    assert_eq!(
        report.claims[0].unverified_reason,
        Some(UnverifiedReason::NoText)
    );
    assert_eq!(report.unsupported_count(), 0);
    let metadata = report.metadata_json();
    assert_eq!(metadata["claimVerdicts"][0]["verdict"], "unverified");
    assert_eq!(metadata["claimVerdicts"][0]["unverifiedReason"], "no_text");
}

#[test]
fn unverified_claims_count_against_neither_side_of_the_ratio() {
    let claim = |verdict, reason| ClaimAssessment {
        sentence: "claim".into(),
        citation_ids: vec![1],
        verdict,
        evidence_quote: None,
        method: VerificationMethod::Lexical,
        confidence: None,
        reason: None,
        unverified_reason: reason,
    };
    let report = GroundingReport::from_assessments(
        vec![
            claim(ClaimVerdict::Supported, None),
            claim(ClaimVerdict::Unsupported, None),
            claim(
                ClaimVerdict::Unverified,
                Some(UnverifiedReason::JudgeFailed),
            ),
            claim(
                ClaimVerdict::Unverified,
                Some(UnverifiedReason::JudgeFailed),
            ),
        ],
        true,
    );
    assert_eq!(report.unsupported_count(), 1);
    assert!((report.grounded_ratio() - 0.5).abs() < f32::EPSILON);
    let metadata = report.metadata_json();
    assert_eq!(metadata["verdictCounts"]["supported"], 1);
    assert_eq!(metadata["verdictCounts"]["unsupported"], 1);
    assert_eq!(metadata["verdictCounts"]["unverified"], 2);
    assert_eq!(metadata["unsupportedClaims"].as_array().unwrap().len(), 1);
}

/// An Explorer answer explains the folder in paragraphs that cite nothing; only
/// what it cites is a claim about the sources. (A sentence beside a marker in
/// its own paragraph takes that marker, see `sentences_with_citations`.)
#[tokio::test]
async fn an_explorer_answer_is_checked_on_its_cited_sentences_only() {
    let sources = vec![source(
        "Reciprocal rank fusion adds one over sixty plus the rank from each list.",
    )];
    let response =
        "Reciprocal rank fusion adds one over sixty plus the rank from each list [s1].\n\n\
                    The loop in this function walks both ranked lists before sorting the scores.";

    let every_sentence = GroundingVerifier::new(None)
        .verify_text(response, &sources)
        .await;
    let cited_only = GroundingVerifier::new(None)
        .cited_only(true)
        .verify_text(response, &sources)
        .await;

    assert_eq!(every_sentence.claims_evaluated, 2);
    assert_eq!(cited_only.claims_evaluated, 1);
    assert_eq!(cited_only.supported_claims, 1);
}

const LEASE_PASSAGE: &str = "A worker holds a lease on the job the broker handed it.";

const SESSION_REPLY: &str = "Good work, you have named that part exactly as the handbook does.\n\n\
     A worker holds a lease on the job the broker handed it [s1].\n\n\
     Let's move on to the next card in your deck, one at a time.\n\n\
     The backoff ladder has six rungs in total, each one longer than the last.";

/// What a tutor says to run the session is not a claim, and the uncited false
/// sentence beside it still is.
#[tokio::test]
async fn a_sentence_that_only_runs_a_session_is_no_claim() {
    let llm = Arc::new(ScriptedLlm::new(vec![
        r#"{"marks":[{"at":"s1"},{"at":"s2"}]}"#,
    ]));
    let report = GroundingVerifier::new(Some(llm.clone()))
        .without_session_talk(true)
        .verify_text(SESSION_REPLY, &[source(LEASE_PASSAGE)])
        .await;

    assert_eq!(
        report.claims_evaluated, 2,
        "{:?}",
        report.unsupported_claims
    );
    assert_eq!(report.supported_claims, 1);
    assert_eq!(report.unsupported_claims.len(), 1);
    assert!(
        report.unsupported_claims[0].contains("six rungs"),
        "{:?}",
        report.unsupported_claims
    );
    assert_eq!(llm.call_count(), 1, "one question for the turn");
}

/// Unsure means checked: nothing is left unflagged because the model could not
/// be read.
#[tokio::test]
async fn every_uncited_sentence_stays_a_claim_when_the_judge_cannot_say() {
    let llm = Arc::new(ScriptedLlm::new(vec!["I could not tell which are which."]));
    let report = GroundingVerifier::new(Some(llm))
        .without_session_talk(true)
        .verify_text(SESSION_REPLY, &[source(LEASE_PASSAGE)])
        .await;

    assert_eq!(report.claims_evaluated, 4);
    assert_eq!(report.unsupported_claims.len(), 3);
}

/// Numbers in a sentence of prose are not an answer: every uncited sentence
/// stays a claim.
#[tokio::test]
async fn numbers_inside_prose_are_not_taken_as_the_judges_answer() {
    let llm = Arc::new(ScriptedLlm::new(vec![
        "Sentence [3] states a fact about the subject; the others run the session.",
    ]));
    let report = GroundingVerifier::new(Some(llm))
        .without_session_talk(true)
        .verify_text(SESSION_REPLY, &[source(LEASE_PASSAGE)])
        .await;

    assert_eq!(report.claims_evaluated, 4);
}

/// Without the judge nothing sorts the sentences, so all of them stay.
#[tokio::test]
async fn a_lexical_check_keeps_every_uncited_sentence() {
    let report = GroundingVerifier::new(None)
        .without_session_talk(true)
        .verify_text(SESSION_REPLY, &[source(LEASE_PASSAGE)])
        .await;

    assert_eq!(report.claims_evaluated, 4);
}

/// An ordinary chat's check costs no extra call.
#[tokio::test]
async fn a_chat_turn_never_asks_which_sentences_run_a_session() {
    let llm = Arc::new(ScriptedLlm::new(vec![
        r#"{"marks":[{"at":"s1"},{"at":"s2"}]}"#,
    ]));
    let report = GroundingVerifier::new(Some(llm.clone()))
        .verify_text(SESSION_REPLY, &[source(LEASE_PASSAGE)])
        .await;

    assert_eq!(report.claims_evaluated, 4);
    assert_eq!(llm.call_count(), 0);
}

/// A quotation its passage does not hold is a finding without a model, and
/// the claims around it still go to the judge.
#[tokio::test]
async fn a_made_up_quotation_is_a_finding_no_model_is_asked_about() {
    let llm = Arc::new(ScriptedLlm::new(vec!["supported"]));
    let verifier = GroundingVerifier::new(Some(llm.clone()));
    let mut passage = source(
        "Once the hold expires with the band still broken, page Marisol Quenby and quote TCK-1836.",
    );
    passage.citation_id = Some(1);
    let answer = "The next step is to \"page Anneke Voskuil and quote TCK-1836\" [s1].";

    let report = verifier.verify_text(answer, &[passage]).await;

    assert_eq!(llm.call_count(), 0);
    assert_eq!(report.unsupported_count(), 1);
    let claim = report.claims.first().unwrap();
    assert_eq!(claim.verdict, ClaimVerdict::Unsupported);
    assert_eq!(claim.method, VerificationMethod::Quote);
    assert_eq!(
        report.metadata_json()["claimVerdicts"][0]["method"],
        "quote"
    );
}
