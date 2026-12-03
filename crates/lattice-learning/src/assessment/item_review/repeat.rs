//! Deterministic structural and prompt-overlap detection and topic extraction
//! for [`super::Item`] repeat checks.
use super::Item;
use crate::assessment_engine::{LearningAssessmentKey as Key, LearningItemFormat};
use std::collections::{HashMap, HashSet};

const MIN_TOKEN_CHARS: usize = 4;
const MIN_BACKGROUND_PLURAL_CHARS: usize = 5;
const MIN_OPEN_WRITTEN_STEM_TOKENS: usize = 10;
const OPEN_WRITTEN_OVERLAP_NUM: usize = 3;
const OPEN_WRITTEN_OVERLAP_DEN: usize = 4;
const MIN_STEM_TOKENS: usize = 14;
const STEM_OVERLAP_NUM: usize = 17;
const STEM_OVERLAP_DEN: usize = 20;
const MIN_MATCHING_TOKENS: usize = 4;
const MATCHING_OVERLAP_NUM: usize = 11;
const MATCHING_OVERLAP_DEN: usize = 20;
const MIN_MATCHING_OUTCOME_TOKENS: usize = 2;
const MIN_MATCHING_OUTCOMES: usize = 2;
const MIN_MATCHING_SHARED_TOKENS: usize = 3;
const MIN_CLOZE_STEM_TOKENS: usize = 2;
const CLOZE_SINGLE_OVERLAP_NUM: usize = 2;
const CLOZE_SINGLE_OVERLAP_DEN: usize = 5;
const MIN_CLOZE_EXACT_SHARED: usize = 2;
const MIN_CLOZE_MULTI_TOKENS: usize = 2;
const MAX_OVERREPRESENTED_TOPICS: usize = 4;
const MIN_OVERREPRESENTED_OCCURRENCES: usize = 2;

/// Structured payload of an item for typed repeat detection, avoiding
/// stringly serialization and re-parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RepeatDetail {
    None,
    Matching(Vec<(String, String)>),
    Cloze(Vec<String>),
    Ordering(Vec<String>),
    MultiSelect(Vec<String>),
}

/// Typed repeat-detection representation of an existing or newly authored item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepeatKey {
    pub stem: String,
    pub detail: RepeatDetail,
}

impl RepeatKey {
    pub(crate) fn of(candidate: &Item) -> Self {
        let detail = match (&candidate.format, &candidate.key) {
            (LearningItemFormat::Matching, Key::Matching(pairs)) if !candidate.left.is_empty() => {
                RepeatDetail::Matching(
                    candidate
                        .left
                        .iter()
                        .zip(pairs)
                        .map(|(left, right)| {
                            let answer = candidate
                                .options
                                .get(*right)
                                .map(String::as_str)
                                .unwrap_or_default();
                            (left.clone(), answer.to_owned())
                        })
                        .collect(),
                )
            }
            (LearningItemFormat::Cloze, Key::Cloze(blanks)) if !blanks.is_empty() => {
                RepeatDetail::Cloze(
                    blanks
                        .iter()
                        .filter_map(|key| key.variants.first().cloned())
                        .collect(),
                )
            }
            (LearningItemFormat::Ordering, Key::Ordering(order)) if !order.is_empty() => {
                RepeatDetail::Ordering(order.clone())
            }
            (LearningItemFormat::MultiSelect, Key::Choices(indices)) if !indices.is_empty() => {
                RepeatDetail::MultiSelect(
                    indices
                        .iter()
                        .filter_map(|index| candidate.options.get(*index).cloned())
                        .collect(),
                )
            }
            _ => RepeatDetail::None,
        };
        Self {
            stem: candidate.prompt.clone(),
            detail,
        }
    }

    pub(crate) fn from_prompt(prompt: impl Into<String>) -> Self {
        Self {
            stem: prompt.into(),
            detail: RepeatDetail::None,
        }
    }

    /// Compact human/model-readable summary for `doNotRepeat` and `learnerHas`
    /// prompt fields. Never parsed back by repeat detection.
    pub(crate) fn describe(&self) -> String {
        match &self.detail {
            RepeatDetail::None => self.stem.clone(),
            RepeatDetail::Matching(pairs) => {
                let summary: Vec<String> = pairs
                    .iter()
                    .map(|(left, right)| format!("{left} -> {right}"))
                    .collect();
                format!("{} [pairs: {}]", self.stem, summary.join("; "))
            }
            RepeatDetail::Cloze(blanks) => {
                format!("{} [blanks: {}]", self.stem, blanks.join(" | "))
            }
            RepeatDetail::Ordering(order) => {
                format!("{} [order: {}]", self.stem, order.join(" -> "))
            }
            RepeatDetail::MultiSelect(picks) => {
                format!("{} [picks: {}]", self.stem, picks.join("; "))
            }
        }
    }

    fn all_tokens(&self, background: &Background) -> HashSet<String> {
        let mut tokens = repeat_content_tokens(&self.stem, background);
        match &self.detail {
            RepeatDetail::None => {}
            RepeatDetail::Matching(pairs) => {
                for (left, right) in pairs {
                    tokens.extend(repeat_content_tokens(left, background));
                    tokens.extend(repeat_content_tokens(right, background));
                }
            }
            RepeatDetail::Cloze(blanks)
            | RepeatDetail::Ordering(blanks)
            | RepeatDetail::MultiSelect(blanks) => {
                for item in blanks {
                    tokens.extend(repeat_content_tokens(item, background));
                }
            }
        }
        tokens
    }
}

/// Formats a compact, format-aware prompt descriptor for `doNotRepeat` and
/// `learnerHas` prompt fields.
pub(crate) fn item_repeat_descriptor(candidate: &Item) -> String {
    RepeatKey::of(candidate).describe()
}

/// Words every question for one outcome shares because the outcome is about
/// them (a steak outcome makes "steak" and "sear" background). They cannot
/// tell two questions for that outcome apart, so repeat detection and the
/// over-covered-topic summary ignore them.
#[derive(Default)]
pub(crate) struct Background(HashSet<String>);

impl Background {
    /// No background words: every content word counts.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self::default()
    }

    /// The content words of the outcome's title and description, with their
    /// singular and plural forms.
    pub(crate) fn from_outcome(title: &str, description: &str) -> Self {
        let mut words = HashSet::new();
        for token in content_tokens(title).chain(content_tokens(description)) {
            if token.chars().count() >= MIN_BACKGROUND_PLURAL_CHARS {
                if let Some(singular) = token.strip_suffix('s') {
                    words.insert(singular.to_string());
                }
            }
            words.insert(format!("{token}s"));
            words.insert(token);
        }
        Self(words)
    }
}

fn content_tokens(text: &str) -> impl Iterator<Item = String> + '_ {
    const STOP: &[&str] = &[
        "with",
        "from",
        "when",
        "that",
        "this",
        "each",
        "your",
        "into",
        "have",
        "been",
        "will",
        "should",
        "which",
        "about",
        "other",
        "scenario",
        "match",
        "following",
        "based",
    ];
    text.split(|ch: char| !ch.is_alphanumeric() && ch != '-')
        .map(|w| w.trim_matches('-').to_lowercase())
        .filter(|w| w.chars().count() >= MIN_TOKEN_CHARS && !STOP.contains(&w.as_str()))
}

fn repeat_content_tokens(text: &str, background: &Background) -> HashSet<String> {
    content_tokens(text)
        .filter(|token| !background.0.contains(token))
        .collect()
}

/// Detects deterministic structural and stem-level overlap for candidate items
/// against previously held/authored typed repeat keys.
pub(crate) fn repeat_overlap_reason(
    candidate: &Item,
    known: &[RepeatKey],
    background: &Background,
) -> Option<String> {
    let key = RepeatKey::of(candidate);
    match &key.detail {
        RepeatDetail::Matching(pairs) => {
            if let Some(reason) = matching_overlap_reason(pairs, known, background) {
                return Some(reason);
            }
        }
        RepeatDetail::Cloze(blanks) => {
            if let Some(reason) = cloze_overlap_reason(&key.stem, blanks, known, background) {
                return Some(reason);
            }
        }
        RepeatDetail::None | RepeatDetail::Ordering(_) | RepeatDetail::MultiSelect(_) => {}
    }

    let cand_stem = repeat_content_tokens(&key.stem, background);
    let is_open_written = matches!(
        candidate.format,
        LearningItemFormat::Explanation | LearningItemFormat::Artifact
    );
    for held in known {
        let held_stem = repeat_content_tokens(&held.stem, background);
        let shared_stem = cand_stem.intersection(&held_stem).count();
        let min_stem = cand_stem.len().min(held_stem.len());
        if is_open_written
            && min_stem >= MIN_OPEN_WRITTEN_STEM_TOKENS
            && shared_stem * OPEN_WRITTEN_OVERLAP_DEN >= min_stem * OPEN_WRITTEN_OVERLAP_NUM
        {
            return Some(
                "It asks for the same written explanation as an existing question.".into(),
            );
        }
        if min_stem >= MIN_STEM_TOKENS
            && shared_stem * STEM_OVERLAP_DEN >= min_stem * STEM_OVERLAP_NUM
        {
            return Some(
                "It repeats the same question scenario and decision as an existing question."
                    .into(),
            );
        }
    }
    None
}

fn pair_tokens(pairs: &[(String, String)], background: &Background) -> HashSet<String> {
    let mut tokens = HashSet::new();
    for (left, right) in pairs {
        tokens.extend(repeat_content_tokens(left, background));
        tokens.extend(repeat_content_tokens(right, background));
    }
    tokens
}

fn matching_overlap_reason(
    pairs: &[(String, String)],
    known: &[RepeatKey],
    background: &Background,
) -> Option<String> {
    let cand_all = pair_tokens(pairs, background);
    let cand_right: Vec<HashSet<String>> = pairs
        .iter()
        .map(|(_, right)| repeat_content_tokens(right, background))
        .collect();
    for held in known {
        let RepeatDetail::Matching(held_pairs) = &held.detail else {
            continue;
        };
        let held_all = pair_tokens(held_pairs, background);
        let shared_all = cand_all.intersection(&held_all).count();
        let min_all = cand_all.len().min(held_all.len());
        if min_all >= MIN_MATCHING_TOKENS
            && shared_all * MATCHING_OVERLAP_DEN >= min_all * MATCHING_OVERLAP_NUM
        {
            return Some("It asks for the same matching decisions as an existing question.".into());
        }
        let held_right: Vec<HashSet<String>> = held_pairs
            .iter()
            .map(|(_, right)| repeat_content_tokens(right, background))
            .collect();
        let matching_outcomes = cand_right
            .iter()
            .filter(|cr| {
                !cr.is_empty()
                    && held_right.iter().any(|hr| {
                        let shared = cr.intersection(hr).count();
                        let min_side = cr.len().min(hr.len());
                        shared >= MIN_MATCHING_OUTCOME_TOKENS
                            && min_side >= MIN_MATCHING_OUTCOME_TOKENS
                            && shared * 2 >= min_side
                    })
            })
            .count();
        if matching_outcomes >= MIN_MATCHING_OUTCOMES && shared_all >= MIN_MATCHING_SHARED_TOKENS {
            return Some("It tests the same matching outcomes as an existing question.".into());
        }
    }
    None
}

fn cloze_overlap_reason(
    stem: &str,
    blanks: &[String],
    known: &[RepeatKey],
    background: &Background,
) -> Option<String> {
    let cand_blanks: Vec<String> = blanks
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let cand_tokens: HashSet<String> = cand_blanks
        .iter()
        .flat_map(|b| repeat_content_tokens(b, background))
        .collect();
    let cand_stem = repeat_content_tokens(stem, background);
    for held in known {
        let RepeatDetail::Cloze(held_raw_blanks) = &held.detail else {
            continue;
        };
        let held_blanks: Vec<String> = held_raw_blanks
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let exact_shared = cand_blanks
            .iter()
            .filter(|b| held_blanks.contains(b))
            .count();
        let held_stem = repeat_content_tokens(&held.stem, background);
        let shared_stem = cand_stem.intersection(&held_stem).count();
        let min_stem = cand_stem.len().min(held_stem.len());
        if cand_blanks.len() == 1 && held_blanks.len() == 1 {
            if exact_shared == 1
                && min_stem >= MIN_CLOZE_STEM_TOKENS
                && shared_stem >= MIN_CLOZE_STEM_TOKENS
                && shared_stem * CLOZE_SINGLE_OVERLAP_DEN >= min_stem * CLOZE_SINGLE_OVERLAP_NUM
            {
                return Some(
                    "It fills the exact same blank answer in the same scenario as an existing cloze question."
                        .into(),
                );
            }
            continue;
        }
        if exact_shared >= MIN_CLOZE_EXACT_SHARED {
            return Some(
                "It fills the exact same blank answers as an existing cloze question.".into(),
            );
        }
        let held_tokens: HashSet<String> = held_blanks
            .iter()
            .flat_map(|b| repeat_content_tokens(b, background))
            .collect();
        let min_toks = cand_tokens.len().min(held_tokens.len());
        let shared_toks = cand_tokens.intersection(&held_tokens).count();
        if min_toks >= MIN_CLOZE_MULTI_TOKENS && shared_toks * 2 >= min_toks && shared_stem >= 1 {
            return Some(
                "It tests the same cloze concept and answers as an existing question.".into(),
            );
        }
    }
    None
}

/// Identifies over-represented topic terms (>= 2 existing items) so authoring rounds
/// steer new items onto distinct untested concepts in the lesson passages.
/// Words of the outcome itself (`background`) are never reported.
pub(crate) fn overrepresented_topics(keys: &[RepeatKey], background: &Background) -> Vec<String> {
    if keys.len() < MIN_OVERREPRESENTED_OCCURRENCES {
        return Vec::new();
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for key in keys {
        for token in key.all_tokens(background) {
            *counts.entry(token).or_insert(0) += 1;
        }
    }
    let mut frequent: Vec<(usize, String)> = counts
        .into_iter()
        .filter(|(_, count)| *count >= MIN_OVERREPRESENTED_OCCURRENCES)
        .map(|(term, count)| (count, term))
        .collect();
    frequent.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    frequent
        .into_iter()
        .take(MAX_OVERREPRESENTED_TOPICS)
        .map(|(_, term)| term)
        .collect()
}
