//! LLM claim judge: asks a model whether the cited passages entail a claim,
//! which the lexical pre-filter cannot see. One claim per request, evidence
//! first and the claim last so llama-server's prompt cache reuses a page's
//! prefix. The verdict label's probability is read from the first token's
//! log-probabilities. No clock bounds the judging: stall detection, the output
//! reservation and app shutdown end a call instead.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use lattice_core::application::contracts::settings::LLMVerificationSettingsDto;
use lattice_core::application::contracts::sources::SourceDto;
#[cfg(test)]
use lattice_core::application::ports::llm_port::CompletionInput;
use lattice_core::application::ports::llm_port::{
    chars_within_tokens, InferencePriority, SamplingOverride,
};
use lattice_core::application::ports::LLMPort;
#[cfg(test)]
use lattice_core::application::services::claim_verification::{
    parse_judge_explanation, parse_verdict_word, verdict_from_logprobs,
};
use lattice_core::application::services::claim_verification::{
    CheckPolicy, ClaimChecker, ClaimVerdict, JudgeOutcome,
};
pub(super) use lattice_core::application::services::claim_verification::{
    ClaimEvidence, ClaimJudgment, MIN_VERDICT_CONFIDENCE,
};
use lattice_core::application::services::evidence_retrieval::extract_normalized_tokens;
use lattice_core::application::services::evidence_retrieval::{
    join_windows, scored_windows, WINDOW_OVERLAP_CHARS,
};
use lattice_core::application::services::grounded_generation::CallOptions;
use lattice_core::application::services::model_contract::ask::{
    ask_each, Alone, Answered, Plain, Says, Settled,
};
use lattice_core::application::services::model_contract::shape::{Authored, Fields, Flagged, Form};
use lattice_core::application::services::model_contract::shown::{
    Drawn, Kind, Scope, Showing, Told,
};
use lattice_core::application::services::model_contract::{Contract, ContractId};
use lattice_core::shared::error::Result;

use super::lexical::{best_sentence, best_windows, passage_text, LexicalClaim, ScoredWindow};

/// Output room for the model's reasoning followed by the public verdict,
/// factual explanation, and exact source quote. Reasoning tokens count toward
/// the provider's output budget even though they are not shown in the verdict.
const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 4096;

/// Between two windows of one page: the text in between was left out.
const WINDOW_SEPARATOR: &str = "\n[…]\n";

/// Sorts the sentences of a tutor's reply that cite nothing. A sentence that
/// does both goes with the claims, so a false one stays flagged whatever
/// surrounds it. See evals/tutor/2026-11-02-FIRST-RUNS.md.
const SESSION_TALK_INSTRUCTIONS: &str = "A tutor's reply is being checked against its course. Below are sentences from its replies, each with its name. Some state something about the subject being taught; those must be checked. Others only run the session: greeting, praising or correcting the learner's words in general terms, saying what comes next, what was saved or how many cards are left, asking the learner to do something. Mark the sentences that only run the session: write {\"marks\": [{\"at\": \"<name>\"}]} with one entry for each, naming the sentence in `at`, and an empty list when none does. Leave out every sentence that states something about the subject. When a sentence does both, leave it out.";

struct SessionTalk;

impl Contract for SessionTalk {
    const ID: ContractId = ContractId::new("session-talk");
    type Input = SessionTalkInput;
}

/// An uncited sentence of a reply, named by its place among them.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sentence {
    at: usize,
    text: Told<String>,
}

impl Kind for Sentence {
    const PREFIX: &'static str = "s";
    const DRAWN: Drawn = Drawn::Itself;
    type Ref = usize;

    fn reference(&self) -> usize {
        self.at
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionTalkInput {
    sentences: Vec<Sentence>,
}

/// A sentence that only runs the session.
#[derive(Debug, Clone, PartialEq)]
struct Marked;

impl Authored for Marked {
    fn form() -> Form {
        Form::new()
    }

    fn read(_fields: &mut Fields<'_, '_>) -> Option<Self> {
        Some(Self)
    }
}

impl Answered for SessionTalk {
    type Answer = Flagged<Sentence, Marked>;
    const ALONE: Alone = Alone::Pending;

    fn says(input: &SessionTalkInput, showing: &mut Showing<'_>) -> Result<Says> {
        let shown = showing.show(&input.sentences)?;
        let listed: Vec<String> = shown
            .iter()
            .map(|(handle, sentence)| format!("{} {}", handle.bracketed(), sentence.text.0))
            .collect();
        let mut says = Says::new(
            SESSION_TALK_INSTRUCTIONS,
            listed.join(
                "
",
            ),
        );
        says.output_tokens = DEFAULT_MAX_OUTPUT_TOKENS as usize;
        Ok(says)
    }
}

/// Whether a claim has anything to be judged against.
#[derive(Debug, Clone)]
pub(super) enum Evidence {
    /// What the claim is judged against, in as many calls as it takes: each
    /// part fits one judge call, best evidence first, and the claim is
    /// supported when any part supports it.
    Found(Vec<ClaimEvidence>),
    /// Every citation resolves, but no cited source has any text: the page was
    /// never archived or came back empty. Nothing was checked.
    NoText,
    /// No citation, or one that points at nothing. A claim with no evidence is
    /// not an unchecked claim: it has nothing behind it.
    NoCitation,
}

pub(super) struct ClaimJudge {
    llm: Arc<dyn LLMPort>,
    /// How the verdict is decoded. Greedy unless the user says otherwise.
    sampling: SamplingOverride,
    max_output_tokens: u32,
}

impl ClaimJudge {
    pub(super) fn new(llm: Arc<dyn LLMPort>) -> Self {
        Self {
            llm,
            // Deterministic by default, so a judge built anywhere cannot inherit a
            // creative model's sampling and flip its verdict between runs.
            sampling: SamplingOverride::deterministic(),
            max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }

    /// Apply the user's sampling settings while retaining enough output room
    /// for reasoning, a verdict, and its supporting explanation.
    pub(super) fn with_tuning(mut self, tuning: &LLMVerificationSettingsDto) -> Self {
        self.sampling = SamplingOverride {
            temperature: Some(tuning.temperature),
            top_p: Some(tuning.top_p),
            top_k: Some(tuning.top_k),
            // The judge's prompt lists the verdict labels just before it
            // answers; a presence penalty would push it off the one it means.
            presence_penalty: Some(0.0),
        };
        self
    }

    pub(super) fn model_name(&self) -> &str {
        self.llm.model_name()
    }

    /// Characters of source text one judge call about `claim` can carry: the
    /// judge's window less both prompts and the answer's room. What does not
    /// fit is judged in a further part.
    pub(super) fn evidence_room_chars(&self, claim: &str) -> usize {
        chars_within_tokens(
            self.checker().evidence_room_tokens(claim),
            self.llm.chars_per_token(),
        )
    }

    fn checker(&self) -> ClaimChecker<'_> {
        ClaimChecker::new(
            self.llm.as_ref(),
            self.sampling,
            self.max_output_tokens,
            CheckPolicy::Chat,
        )
    }

    /// The positions in `sentences` of those that say something about the
    /// subject: every one the model did not mark as only running the session.
    /// `None` when the model could not be asked: nothing is settled then.
    pub(super) async fn about_the_subject(&self, sentences: &[&str]) -> Option<HashSet<usize>> {
        let asked: Vec<Sentence> = sentences
            .iter()
            .enumerate()
            .map(|(at, sentence)| Sentence {
                at,
                text: Told((*sentence).to_owned()),
            })
            .collect();
        let call = CallOptions {
            priority: InferencePriority::Verification,
            sampling: Some(self.sampling),
            no_time_limit: true,
            ..Default::default()
        };
        let mut scope = Scope::for_question();
        let settled = ask_each::<SessionTalk>(
            self.llm.as_ref(),
            &Plain,
            &mut scope,
            &asked,
            |open, _| SessionTalkInput {
                sentences: open.iter().map(|sentence| (*sentence).clone()).collect(),
            },
            &call,
        )
        .await
        .inspect_err(|error| warn!(%error, "Could not sort a reply's uncited sentences"))
        .ok()?;
        Some(
            settled
                .iter()
                .enumerate()
                .filter(|(_, settled)| !matches!(settled, Settled::Answered(Some(_))))
                .map(|(position, _)| position)
                .collect(),
        )
    }

    /// Judges each `(claim index, claim text, evidence)`, keyed back by index.
    /// Parts go round by round (every claim's best part, then each open claim's
    /// second), so a claim citing a long page does not hold back the others; a
    /// round's calls are submitted at once at verification priority.
    pub(super) async fn judge_claims(
        &self,
        requests: &[(usize, &str, Vec<ClaimEvidence>)],
    ) -> HashMap<usize, ClaimJudgment> {
        let mut judgments = HashMap::new();
        if requests.is_empty() {
            return judgments;
        }

        let mut tallies: Vec<Tally> = requests.iter().map(|_| Tally::default()).collect();
        let rounds = requests
            .iter()
            .map(|(_, _, parts)| parts.len())
            .max()
            .unwrap_or(0);
        for round in 0..rounds {
            // Boxed: the borrowed `async fn` futures otherwise trip the
            // compiler's higher-ranked `Send` check once the whole turn is
            // spawned.
            let calls: Vec<BoxFuture<'_, (usize, ClaimJudgment)>> = requests
                .iter()
                .enumerate()
                .filter(|(slot, _)| tallies.get(*slot).is_some_and(Tally::is_open))
                .filter_map(|(slot, (_, claim, parts))| {
                    let part = parts.get(round)?;
                    Some(
                        async move {
                            (
                                slot,
                                founded(claim, self.checker().check(claim, part).await),
                            )
                        }
                        .boxed(),
                    )
                })
                .collect();
            let mut calls: futures::stream::FuturesUnordered<_> = calls.into_iter().collect();
            while let Some((slot, judgment)) = calls.next().await {
                if let Some(tally) = tallies.get_mut(slot) {
                    tally.record(judgment);
                }
            }
        }
        for ((index, _, _), tally) in requests.iter().zip(tallies) {
            judgments.insert(*index, tally.finish());
        }

        let judged = judgments
            .values()
            .filter(|judgment| matches!(judgment, ClaimJudgment::Judged(_)))
            .count();
        debug!(
            judged,
            requested = requests.len(),
            model = self.llm.model_name(),
            "Claim judge finished"
        );
        judgments
    }
}

/// What the parts of one claim judged so far add up to. The first part that
/// confidently supports the claim settles it; otherwise the strongest finding
/// wins. A part that could not be judged settles the claim as unchecked and
/// its later parts are not asked.
#[derive(Default)]
struct Tally {
    strongest: Option<JudgeOutcome>,
    settled: Option<ClaimJudgment>,
}

impl Tally {
    fn is_open(&self) -> bool {
        self.settled.is_none()
    }

    fn record(&mut self, judgment: ClaimJudgment) {
        match judgment {
            ClaimJudgment::Judged(outcome) => {
                if outcome.verdict == ClaimVerdict::Supported && confident(&outcome) {
                    self.settled = Some(ClaimJudgment::Judged(outcome));
                    return;
                }
                self.strongest = Some(match self.strongest.take() {
                    Some(held) if finding_rank(&held) >= finding_rank(&outcome) => held,
                    _ => outcome,
                });
            }
            unjudged => self.settled = Some(unjudged),
        }
    }

    fn finish(self) -> ClaimJudgment {
        if let Some(settled) = self.settled {
            return settled;
        }
        self.strongest
            .map_or(ClaimJudgment::Unusable, ClaimJudgment::Judged)
    }
}

/// A contradiction rests on the passage words that state the incompatible
/// fact. A quote holding none of the claim's words states nothing about it, so
/// all the judge found is that the passage does not state the claim.
fn founded(claim: &str, judgment: ClaimJudgment) -> ClaimJudgment {
    let quotes_the_claim = |outcome: &JudgeOutcome| {
        outcome
            .quote
            .as_deref()
            .map(extract_normalized_tokens)
            .is_some_and(|quoted| !quoted.is_disjoint(&extract_normalized_tokens(claim)))
    };
    match judgment {
        ClaimJudgment::Judged(outcome)
            if outcome.verdict == ClaimVerdict::Contradicted && !quotes_the_claim(&outcome) =>
        {
            ClaimJudgment::Judged(JudgeOutcome {
                verdict: ClaimVerdict::Unsupported,
                quote: None,
                reason: Some("The cited passage does not state this.".into()),
                confidence: outcome.confidence,
                uncertain: false,
            })
        }
        other => other,
    }
}

/// Whether a verdict is confident enough to stand. `None` confidence means the
/// provider reported no logprobs (cloud providers never do), and the confidence
/// gate is then off: the verdict counts as confident.
fn confident(outcome: &JudgeOutcome) -> bool {
    outcome
        .confidence
        .is_none_or(|confidence| confidence >= MIN_VERDICT_CONFIDENCE)
}

/// How strong a finding is when no part supported a claim confidently: a
/// hesitant support first, since the reader is then told the check was unsure
/// rather than shown a negative it did not establish; then a contradiction,
/// which a passage stated outright; then a missing fact. Ties go to the
/// surer verdict.
fn finding_rank(outcome: &JudgeOutcome) -> (u8, u32) {
    let kind = match outcome.verdict {
        ClaimVerdict::Supported => 3,
        ClaimVerdict::Contradicted => 2,
        _ => 1,
    };
    let sureness = outcome
        .confidence
        .map(|confidence| (confidence.clamp(0.0, 1.0) * 1_000.0) as u32)
        .unwrap_or(1_000);
    (kind, sureness)
}

/// The label line a cited source's text sits under in a judge prompt.
fn source_label(citation_id: u32) -> String {
    format!("[{citation_id}]\n")
}

/// Between two sources' blocks in one judge prompt.
const BLOCK_SEPARATOR: &str = "\n\n";

/// The evidence one claim is judged against, in parts that each fit `room`
/// characters. Whole texts when they fit one call; otherwise each source's
/// overlapping windows ranked against the claim, best of every source first,
/// until every window has a place. Only the passages the claim cites: a
/// sentence that cites nothing has no evidence.
pub(super) fn evidence_for(claim: &LexicalClaim, sources: &[SourceDto], room: usize) -> Evidence {
    if claim.citation_ids.is_empty() || claim.citation_ids.len() != claim.cited_source_indices.len()
    {
        return Evidence::NoCitation;
    }

    // (citation number, text) per cited source with any text.
    let mut cited: Vec<(u32, &str)> = Vec::new();
    for &idx in &claim.cited_source_indices {
        let Some(source) = sources.get(idx) else {
            return Evidence::NoCitation;
        };
        let body = passage_text(source);
        if body.trim().is_empty() {
            continue;
        }
        let citation_id = source
            .citation_id
            .unwrap_or_else(|| u32::try_from(idx + 1).unwrap_or(u32::MAX));
        cited.push((citation_id, body.trim()));
    }
    if cited.is_empty() {
        return Evidence::NoText;
    }

    let blocks: Vec<String> = cited
        .iter()
        .map(|(citation_id, body)| format!("{}{body}", source_label(*citation_id)))
        .collect();
    let whole_cost = blocks
        .iter()
        .map(|block| block.chars().count())
        .sum::<usize>()
        + BLOCK_SEPARATOR.len() * blocks.len().saturating_sub(1);
    if whole_cost <= room {
        let quote = cited
            .iter()
            .filter_map(|(_, body)| best_windows(&claim.claim_text, body, 1).into_iter().next())
            .max_by_key(|window| window.score)
            .and_then(|window| best_sentence(&claim.claim_text, &window.text));
        return Evidence::Found(vec![ClaimEvidence {
            text: blocks.join(BLOCK_SEPARATOR),
            quote,
        }]);
    }

    // (citation number, windows best first) per source with any window that
    // shares the claim's vocabulary.
    let per_source: Vec<(u32, Vec<ScoredWindow>)> = cited
        .iter()
        .map(|(citation_id, body)| {
            // Every window, best first; stable, so equal scores keep page
            // order. A window sharing no words with the claim is kept, in
            // the last parts: a paraphrase shares none and is still support.
            let mut windows = scored_windows(&claim.claim_text, body);
            windows.sort_by_key(|window| std::cmp::Reverse(window.score));
            (*citation_id, windows)
        })
        .filter(|(_, windows)| !windows.is_empty())
        .collect();
    if per_source.is_empty() {
        return Evidence::NoText;
    }

    let deepest = per_source
        .iter()
        .map(|(_, windows)| windows.len())
        .max()
        .unwrap_or(0);
    let mut ranked: Vec<(usize, &ScoredWindow)> = Vec::new();
    for rank in 0..deepest {
        for (slot, (_, windows)) in per_source.iter().enumerate() {
            if let Some(window) = windows.get(rank) {
                ranked.push((slot, window));
            }
        }
    }

    let empty_part = || vec![Vec::<&ScoredWindow>::new(); per_source.len()];
    let mut parts: Vec<Vec<Vec<&ScoredWindow>>> = Vec::new();
    let mut current = empty_part();
    let mut used = 0usize;
    for (slot, window) in ranked {
        let Some(citation_id) = per_source.get(slot).map(|(id, _)| *id) else {
            continue;
        };
        let mut cost = rendered_cost(
            current.get(slot).map_or(&[][..], Vec::as_slice),
            window,
            citation_id,
        );
        // A part always takes at least one window: a claim is never judged
        // against nothing because one window was long.
        if used > 0 && used + cost > room {
            parts.push(std::mem::replace(&mut current, empty_part()));
            used = 0;
            cost = window.text.chars().count()
                + source_label(citation_id).chars().count()
                + BLOCK_SEPARATOR.len();
        }
        if let Some(list) = current.get_mut(slot) {
            list.push(window);
        }
        used += cost;
    }
    if used > 0 {
        parts.push(current);
    }

    Evidence::Found(
        parts
            .into_iter()
            .map(|part| render_part(&claim.claim_text, &per_source, part))
            .collect(),
    )
}

/// What adding `window` to the windows `taken` from its source adds to the
/// rendered part: overlapping neighbours show their shared text once, so a
/// window next to one already taken costs only what it adds.
fn rendered_cost(taken: &[&ScoredWindow], window: &ScoredWindow, citation_id: u32) -> usize {
    let length = window.text.chars().count();
    if taken.is_empty() {
        return length + source_label(citation_id).chars().count() + BLOCK_SEPARATOR.len();
    }
    let beside =
        |index: Option<usize>| index.is_some_and(|index| taken.iter().any(|t| t.index == index));
    let left = beside(window.index.checked_sub(1));
    let right = beside(window.index.checked_add(1));
    match (left, right) {
        (true, true) => length
            .saturating_sub(2 * WINDOW_OVERLAP_CHARS)
            .saturating_sub(WINDOW_SEPARATOR.chars().count()),
        (true, false) | (false, true) => length.saturating_sub(WINDOW_OVERLAP_CHARS),
        (false, false) => length + WINDOW_SEPARATOR.chars().count(),
    }
}

/// One judge call's evidence: each source's windows in reading order under
/// its citation number, and the best window's closest sentence as the quote.
fn render_part(
    claim: &str,
    per_source: &[(u32, Vec<ScoredWindow>)],
    part: Vec<Vec<&ScoredWindow>>,
) -> ClaimEvidence {
    let mut blocks = Vec::new();
    for ((citation_id, _), windows) in per_source.iter().zip(&part) {
        if windows.is_empty() {
            continue;
        }
        blocks.push(format!(
            "{}{}",
            source_label(*citation_id),
            join_windows(windows, WINDOW_SEPARATOR)
        ));
    }
    let quote = part
        .iter()
        .flatten()
        .max_by_key(|window| window.score)
        .and_then(|window| best_sentence(claim, &window.text));
    ClaimEvidence {
        text: blocks.join(BLOCK_SEPARATOR),
        quote,
    }
}

#[cfg(test)]
mod tests;
