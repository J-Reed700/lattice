//! One canonical policy deciding which claims, sentences, blocks, and
//! questions are not verified across the report, learner view, ledger, and
//! quiz-bank grounding.

use super::learner_view::{resolved, ClaimStates};
use super::resolution::{standing, Resolution, Standing};
use super::{ClaimVerdict, Finding, LessonVerificationReport};
use crate::lesson_evidence::{LearningClaimResolutionDto, UnverifiedReasonDto};
use lattice_core::domain::learning::claim_review::{
    ClaimState, Class, Ledger, UnitKind, UnverifiedReason,
};
use std::collections::{HashMap, HashSet};

/// An active unverified or unsettled claim on a lesson unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnverifiedClaim {
    pub unit_index: usize,
    pub span: Option<(usize, usize)>,
    pub quote: String,
}

/// Per-block counts of claims that matter for grounding.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlockClaimCounts {
    pub unverified: usize,
    pub verified: usize,
    pub consistent: usize,
}

impl BlockClaimCounts {
    pub(crate) fn is_ungrounded_dominated(self) -> bool {
        self.unverified > self.verified + self.consistent && self.unverified >= 2
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaimStatus {
    Unverified,
    Verified,
    Confirmed,
    Consistent,
}

impl ClaimStatus {
    fn is_unverified(self) -> bool {
        self == Self::Unverified
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaimSite {
    /// Block body (or any report finding with `unit < block_count`).
    BlockBody,
    /// Non-body block claim in the ledger (not stripped from block bodies,
    /// but its unverified quote still taints bank items).
    BlockOther,
    /// Question or answer-key claim (`unit >= block_count`).
    Question,
}

#[derive(Debug, Clone)]
struct EvaluatedClaim {
    unit_index: usize,
    site: Option<ClaimSite>,
    span: Option<(usize, usize)>,
    quote: String,
    status: ClaimStatus,
}

/// Canonical decision surface for unverified claims and same-sentence
/// propagation.
#[derive(Debug, Clone, Default)]
pub(crate) struct UnverifiedPolicy {
    claims: Vec<EvaluatedClaim>,
}

impl UnverifiedPolicy {
    /// Evaluates every claim in `report` (`finding.is_claim()`) with
    /// same-sentence propagation.
    pub(crate) fn from_report(report: &LessonVerificationReport) -> Self {
        Self::from_report_with_states(report, &ClaimStates::default())
    }

    /// Evaluates every claim in `report`, preferring `states` from the claim
    /// ledger when present and falling back to each finding's published
    /// resolution.
    pub(crate) fn from_report_with_states(
        report: &LessonVerificationReport,
        states: &ClaimStates,
    ) -> Self {
        let finding_claims: HashSet<&str> = report
            .findings
            .iter()
            .filter_map(|finding| finding.claim_id.as_deref())
            .collect();
        let active_findings: Vec<&Finding> = report
            .findings
            .iter()
            .filter(|finding| finding.is_claim())
            .collect();
        let unverified = unverified_sentences_with_states(
            active_findings.iter().copied(),
            states,
            &finding_claims,
        );

        let claims = active_findings
            .into_iter()
            .map(|finding| {
                let (stood, verified) = resolved(finding, states, &finding_claims);
                let in_ledger = finding
                    .claim_id
                    .as_ref()
                    .is_some_and(|id| states.states.contains_key(id));
                let shared = unverified
                    .get(&(finding.unit, finding.quote.as_str()))
                    .copied();
                let (resolution, _, _) = told(
                    stood.as_ref(),
                    verified,
                    finding.verdict,
                    (false, in_ledger),
                    shared,
                );
                let status = match resolution {
                    LearningClaimResolutionDto::ConfirmedByYou => ClaimStatus::Confirmed,
                    LearningClaimResolutionDto::Verified => ClaimStatus::Verified,
                    LearningClaimResolutionDto::NotVerified
                    | LearningClaimResolutionDto::SourceRemoved => ClaimStatus::Unverified,
                };
                EvaluatedClaim {
                    unit_index: finding.unit,
                    site: None,
                    span: None,
                    quote: finding.quote.clone(),
                    status,
                }
            })
            .collect();

        Self { claims }
    }

    /// Evaluates every active claim in `ledger` (`is_claim` and not
    /// `Edited`/`Removed`), applying the same shared-sentence propagation rule
    /// as reports and the learner view.
    pub(crate) fn from_ledger(ledger: &Ledger) -> Self {
        let by_id: HashMap<&str, &ClaimState> = ledger
            .claims
            .iter()
            .map(|entry| (entry.claim_id().0.as_str(), entry.state()))
            .collect();
        let active: Vec<_> = ledger
            .claims
            .iter()
            .filter(|entry| {
                entry.class().is_none_or(|class| class != Class::Internal)
                    && !matches!(
                        entry.state(),
                        ClaimState::Edited { .. } | ClaimState::Removed { .. }
                    )
            })
            .collect();

        let unverified_sentences: HashSet<(usize, &str)> = active
            .iter()
            .filter(|entry| Self::is_state_active_unverified(entry.state(), &by_id))
            .map(|entry| {
                let loc = entry.location();
                (loc.unit_index, loc.quote.as_str())
            })
            .collect();

        let claims = active
            .into_iter()
            .filter_map(|entry| {
                let loc = entry.location();
                let state = entry.state();
                let status = match standing(state, &|id| by_id.get(id.0.as_str()).copied()) {
                    Standing::Gone => return None,
                    Standing::Resolved(Resolution::Confirmed { .. }) => ClaimStatus::Confirmed,
                    Standing::Resolved(Resolution::Unverified { .. }) | Standing::Unsettled => {
                        ClaimStatus::Unverified
                    }
                    Standing::Verified => {
                        if unverified_sentences.contains(&(loc.unit_index, loc.quote.as_str())) {
                            ClaimStatus::Unverified
                        } else if matches!(state, ClaimState::Consistent { .. }) {
                            ClaimStatus::Consistent
                        } else {
                            ClaimStatus::Verified
                        }
                    }
                };
                let site = match loc.unit_kind {
                    UnitKind::Block if loc.field == "body" => ClaimSite::BlockBody,
                    UnitKind::Block => ClaimSite::BlockOther,
                    UnitKind::Question | UnitKind::AnswerKey => ClaimSite::Question,
                };
                Some(EvaluatedClaim {
                    unit_index: loc.unit_index,
                    site: Some(site),
                    span: loc.span,
                    quote: loc.quote.clone(),
                    status,
                })
            })
            .collect();

        Self { claims }
    }

    /// Whether `state` currently stands as unverified (`no_source` /
    /// unsupported) or still unsettled (excluding edited/removed claims).
    pub(crate) fn is_state_active_unverified(
        state: &ClaimState,
        by_id: &HashMap<&str, &ClaimState>,
    ) -> bool {
        if matches!(
            state,
            ClaimState::Edited { .. } | ClaimState::Removed { .. }
        ) {
            return false;
        }
        matches!(
            standing(state, &|id| by_id.get(id.0.as_str()).copied()),
            Standing::Resolved(Resolution::Unverified { .. }) | Standing::Unsettled
        )
    }

    /// Total number of unverified claims across the lesson.
    pub(crate) fn unverified_count(&self) -> usize {
        self.claims
            .iter()
            .filter(|claim| claim.status.is_unverified())
            .count()
    }

    /// Unverified block-body claims keyed by block ordinal (`unit < block_count`).
    pub(crate) fn unverified_block_claims(
        &self,
        block_count: usize,
    ) -> HashMap<usize, Vec<UnverifiedClaim>> {
        let mut by_block: HashMap<usize, Vec<UnverifiedClaim>> = HashMap::new();
        for claim in &self.claims {
            if claim.status.is_unverified() && claim.is_block_body(block_count) {
                by_block
                    .entry(claim.unit_index)
                    .or_default()
                    .push(UnverifiedClaim {
                        unit_index: claim.unit_index,
                        span: claim.span,
                        quote: claim.quote.clone(),
                    });
            }
        }
        by_block
    }

    /// Non-empty unverified block quotes keyed by block ordinal (`unit < block_count`).
    pub(crate) fn unverified_block_quotes(
        &self,
        block_count: usize,
    ) -> HashMap<usize, Vec<String>> {
        let mut by_block: HashMap<usize, Vec<String>> = HashMap::new();
        for claim in &self.claims {
            if claim.status.is_unverified()
                && claim.is_block(block_count)
                && !claim.quote.trim().is_empty()
            {
                by_block
                    .entry(claim.unit_index)
                    .or_default()
                    .push(claim.quote.clone());
            }
        }
        by_block
    }

    /// Counts `(unverified, verified, consistent)` per block ordinal (`unit < block_count`).
    pub(crate) fn block_claim_counts(
        &self,
        block_count: usize,
    ) -> HashMap<usize, BlockClaimCounts> {
        let mut counts: HashMap<usize, BlockClaimCounts> = HashMap::new();
        for claim in &self.claims {
            if claim.is_block_body(block_count) {
                let entry = counts.entry(claim.unit_index).or_default();
                match claim.status {
                    ClaimStatus::Unverified => entry.unverified += 1,
                    ClaimStatus::Verified | ClaimStatus::Confirmed => entry.verified += 1,
                    ClaimStatus::Consistent => entry.consistent += 1,
                }
            }
        }
        counts
    }

    /// Question indices (`0..questions.len()`) whose unit (`>= block_count`)
    /// carries any unverified or unsettled claim.
    pub(crate) fn unverified_question_indices(&self, block_count: usize) -> HashSet<usize> {
        self.claims
            .iter()
            .filter(|claim| claim.status.is_unverified() && claim.is_question(block_count))
            .map(|claim| claim.unit_index - block_count)
            .collect()
    }
}

impl EvaluatedClaim {
    fn is_block_body(&self, block_count: usize) -> bool {
        self.unit_index < block_count && matches!(self.site, None | Some(ClaimSite::BlockBody))
    }

    fn is_block(&self, block_count: usize) -> bool {
        self.unit_index < block_count
            && matches!(
                self.site,
                None | Some(ClaimSite::BlockBody | ClaimSite::BlockOther)
            )
    }

    fn is_question(&self, block_count: usize) -> bool {
        self.unit_index >= block_count && matches!(self.site, None | Some(ClaimSite::Question))
    }
}

fn own_unverified_reason(
    stood: Option<&Resolution>,
    verified: bool,
    verdict: ClaimVerdict,
) -> Option<UnverifiedReason> {
    match stood {
        Some(Resolution::Unverified { reason }) => Some(*reason),
        None if verdict != ClaimVerdict::Supported && !verified => Some(
            verdict
                .failure(true)
                .map_or(UnverifiedReason::Unsupported, |kind| {
                    UnverifiedReason::of(&kind)
                }),
        ),
        _ => None,
    }
}

/// Each sentence that carries an unverified or unsettled claim, and why.
pub(super) fn unverified_sentences_with_states<'a>(
    claims: impl Iterator<Item = &'a Finding>,
    states: &'a ClaimStates,
    finding_claims: &HashSet<&str>,
) -> HashMap<(usize, &'a str), UnverifiedReason> {
    let mut map: HashMap<(usize, &'a str), UnverifiedReason> = HashMap::new();
    for finding in claims {
        let (stood, verified) = resolved(finding, states, finding_claims);
        if let Some(reason) = own_unverified_reason(stood.as_ref(), verified, finding.verdict) {
            map.entry((finding.unit, finding.quote.as_str()))
                .or_insert(reason);
        }
    }
    if !finding_claims.is_empty() {
        for (id, unit, quote) in &states.places {
            if finding_claims.contains(id.as_str()) {
                continue;
            }
            let Some(state) = states.states.get(id) else {
                continue;
            };
            if matches!(
                state,
                ClaimState::Edited { .. } | ClaimState::Removed { .. }
            ) {
                continue;
            }
            let reason = match standing(state, &|cid| states.states.get(&cid.0)) {
                Standing::Resolved(Resolution::Unverified { reason }) => Some(reason),
                Standing::Unsettled => Some(UnverifiedReason::Unchecked),
                Standing::Verified
                | Standing::Resolved(Resolution::Confirmed { .. })
                | Standing::Gone => None,
            };
            if let Some(reason) = reason {
                map.entry((*unit, quote.as_str())).or_insert(reason);
            }
        }
    }
    map
}

/// What the learner is told of a claim: `stood`, its resolution as it stands;
/// `verified`, the ledger verified it; `verdict`, its finding's; `source_removed`,
/// a source it stood on is gone (`in_ledger`: the ledger knows the claim); and
/// `sentence`, why another claim on its sentence was published not verified.
pub(super) fn told(
    stood: Option<&Resolution>,
    verified: bool,
    verdict: ClaimVerdict,
    (source_removed, in_ledger): (bool, bool),
    sentence: Option<UnverifiedReason>,
) -> (
    LearningClaimResolutionDto,
    Option<String>,
    Option<UnverifiedReasonDto>,
) {
    use LearningClaimResolutionDto::{ConfirmedByYou, NotVerified, SourceRemoved, Verified};
    match stood {
        _ if in_ledger && source_removed => (SourceRemoved, None, None),
        Some(Resolution::Confirmed { note, .. }) => (ConfirmedByYou, note.clone(), None),
        Some(Resolution::Unverified { reason }) => (NotVerified, None, Some((*reason).into())),
        None if verdict != ClaimVerdict::Supported && !verified => {
            let reason = verdict
                .failure(true)
                .map_or(UnverifiedReason::Unsupported, |kind| {
                    UnverifiedReason::of(&kind)
                });
            (NotVerified, None, Some(reason.into()))
        }
        None if source_removed => (SourceRemoved, None, None),
        None => match sentence {
            Some(reason) => (NotVerified, None, Some(reason.into())),
            None => (Verified, None, None),
        },
    }
}
