//! Typed gap records and independent-source filtering for lesson reference
//! research.

use super::claim_kind::infer_gap_metadata;
use super::*;
use crate::lessons::content_verification::provenance_gate::FindingTrust;
use lattice_core::domain::provenance::{ClaimKind, Decision, Missing, NextStep, TemporalScope};
use std::collections::BTreeSet;

/// Structured gap sent to the reference research planner and selector.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResearchGap {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub missing_evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who_measured: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owner_origin_hints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_independent_source: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub independent_of: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_newer_than: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planned_queries: Vec<String>,
}

/// Serializes `gaps` into prompt JSON objects once at the model-call boundary.
pub(super) fn as_values(gaps: &[ResearchGap]) -> Vec<Value> {
    gaps.iter()
        .filter_map(|gap| serde_json::to_value(gap).ok())
        .collect()
}

/// Builds the planner/selector gap record for `finding`, including any
/// trust-profile metadata (claim kind, subject, owner hints, independence, and
/// staleness) so `web_research::plan_needs` can target primary sources directly.
/// When `finding.trust` is absent (`no_source` claim gaps), infers `kind` and
/// a public `subject` without leaking ungrounded company names.
pub(super) fn claim_gap(
    finding: &Finding,
    missing_reason: &str,
    sources: &[LearningSourceDto],
    topic: &str,
    companies: &[String],
) -> ResearchGap {
    let Some(trust) = &finding.trust else {
        let (kind, subject) = infer_gap_metadata(&finding.statement, topic, companies);
        return ResearchGap {
            claim: Some(finding.statement.clone()),
            missing_evidence: missing_reason.to_owned(),
            kind: Some(kind.as_str().to_owned()),
            subject,
            ..Default::default()
        };
    };

    let who_measured = (trust.profile.kind == ClaimKind::Measurement)
        .then_some(trust.profile.measurement_origin.as_deref())
        .flatten()
        .map(str::trim)
        .filter(|measured| !measured.is_empty())
        .map(str::to_owned);

    let mut needs_independent_source = None;
    let mut independent_of = Vec::new();
    let mut needs_newer_than = None;

    if let Decision::Insufficient { missing, next, .. } = &trust.decision {
        let needs_independent = matches!(
            missing,
            Missing::NoIndependentCorroboration { .. } | Missing::OnlyTestimonial
        ) || next
            .iter()
            .any(|step| matches!(step, NextStep::SearchIndependent));
        if needs_independent {
            needs_independent_source = Some(true);
            independent_of = support_hosts(trust, sources);
        }

        let is_stale = matches!(missing, Missing::OnlyStale { .. })
            || next
                .iter()
                .any(|step| matches!(step, NextStep::FetchNewer { .. }));
        if is_stale {
            needs_newer_than = newer_than_day(trust);
        }
    }

    ResearchGap {
        claim: Some(finding.statement.clone()),
        missing_evidence: missing_reason.to_owned(),
        kind: Some(trust.profile.kind.as_str().to_owned()),
        subject: trust
            .profile
            .subject
            .as_ref()
            .map(|subject| subject.name.clone()),
        who_measured,
        owner_origin_hints: owner_origin_hints(trust),
        needs_independent_source,
        independent_of,
        needs_newer_than,
        ..Default::default()
    }
}

/// Builds a topic-gap record, preserving any planned keyword queries from
/// `evidence::plan` so `web_research::plan_needs` builds directly on them.
pub(super) fn topic_gap(topic: &str, planned_queries: &[String]) -> ResearchGap {
    let planned_queries: Vec<String> = planned_queries
        .iter()
        .map(|query| query.trim())
        .filter(|query| !query.is_empty())
        .map(str::to_owned)
        .collect();
    ResearchGap {
        topic: Some(topic.to_owned()),
        missing_evidence: "No saved reference covers this lesson topic".to_owned(),
        planned_queries,
        ..Default::default()
    }
}

fn owner_origin_hints(trust: &FindingTrust) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |hint: &str| {
        let trimmed = hint.trim().trim_end_matches('.');
        if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
            out.push(trimmed.to_owned());
        }
    };
    for support in &trust.supports {
        for hint in &support.owner_hints {
            push(hint);
        }
    }
    if let Decision::Insufficient { next, .. } = &trust.decision {
        for step in next {
            if let NextStep::SearchOwner { origin_hints } = step {
                for hint in origin_hints {
                    push(hint);
                }
            }
        }
    }
    out
}

fn support_hosts(trust: &FindingTrust, sources: &[LearningSourceDto]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut hosts = Vec::new();
    for support in &trust.supports {
        let Some(url) = sources
            .iter()
            .find(|source| source.id == support.source_version_id)
            .and_then(|source| source.url.as_deref())
        else {
            continue;
        };
        if let Ok(parsed) = url::Url::parse(url) {
            if let Some(host) = parsed.host_str() {
                let lower = host.to_ascii_lowercase();
                if seen.insert(lower.clone()) {
                    hosts.push(lower);
                }
            }
        }
    }
    hosts
}

fn newer_than_day(trust: &FindingTrust) -> Option<String> {
    let timestamp = trust
        .supports
        .iter()
        .filter_map(|support| support.dates.published.or(support.dates.modified))
        .max()
        .or(match trust.profile.temporal {
            TemporalScope::Since { date: Some(ts), .. } | TemporalScope::AsOf { date: ts } => {
                Some(ts)
            }
            _ => None,
        })?;
    chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
}

/// Drops search candidates whose URL host belongs to `independentOf` when the
/// served gap explicitly asked for an independent source.
pub(super) fn filter_independent(
    gap: Option<&ResearchGap>,
    candidates: Vec<web_research::Candidate>,
) -> (Vec<web_research::Candidate>, Vec<String>) {
    let Some(gap) = gap.filter(|gap| gap.needs_independent_source == Some(true)) else {
        return (candidates, Vec::new());
    };
    if gap.independent_of.is_empty() {
        return (candidates, Vec::new());
    }
    let mut kept = Vec::with_capacity(candidates.len());
    let mut dropped_urls = Vec::new();
    for candidate in candidates {
        if super::super::provenance_gate::owner_hinted(&candidate.result.url, &gap.independent_of) {
            dropped_urls.push(candidate.result.url);
        } else {
            kept.push(candidate);
        }
    }
    (kept, dropped_urls)
}
