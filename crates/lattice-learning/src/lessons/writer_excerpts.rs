//! The writer's excerpts in the requests that carry its prompt beside the
//! lesson it wrote: the teaching review and the teaching repair.

use lattice_core::application::ports::LLMPort;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// The writer's excerpts, taken out of its prompt. The writer packed them into
/// the room its own request left, so a request that carries them beside the
/// lesson does not fit a small window whole: it is sent with those that fit,
/// the ones the lesson cites first. They are a partial selection already
/// (`LESSON_REVIEW_EVIDENCE_SCOPE`), and quotations and claims are checked
/// against the saved sources, not this copy.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct WriterExcerpts {
    excerpts: Vec<Value>,
    /// Each excerpt's position and tokens, the cited first.
    order: Vec<(usize, usize)>,
}

impl WriterExcerpts {
    /// The excerpts out of the writer's prompt `context`, the ones `candidate`
    /// cites first. `None` when it carries none.
    pub(super) fn take(llm: &dyn LLMPort, context: &mut Value, candidate: &Value) -> Option<Self> {
        let mut excerpts = match context.get_mut("sources") {
            Some(Value::Array(sources)) if !sources.is_empty() => std::mem::take(sources),
            _ => return None,
        };
        for excerpt in &mut excerpts {
            if let Some(slot) = excerpt.get_mut("excerpt") {
                if let Some(raw) = slot.as_str() {
                    let cleaned = lattice_core::shared::text::strip_scraped_chrome(raw);
                    if cleaned != raw {
                        *slot = Value::String(cleaned);
                    }
                }
            }
        }
        let cited = cited_sources(candidate);
        let (mut order, uncited): (Vec<_>, Vec<_>) = excerpts
            .iter()
            .enumerate()
            .map(|(position, excerpt)| {
                let is_cited = excerpt
                    .get("sourceIndex")
                    .and_then(Value::as_u64)
                    .is_some_and(|index| cited.contains(&index));
                // The comma that joins it to the one before it.
                (
                    position,
                    llm.count_tokens(&excerpt.to_string()) + 1,
                    is_cited,
                )
            })
            .partition(|(_, _, is_cited)| *is_cited);
        order.extend(uncited);
        Some(Self {
            excerpts,
            order: order
                .into_iter()
                .map(|(position, tokens, _)| (position, tokens))
                .collect(),
        })
    }

    /// The excerpts, the cited first.
    pub(super) fn ranked(&self) -> Vec<Value> {
        self.order
            .iter()
            .filter_map(|(position, _)| self.excerpts.get(*position).cloned())
            .collect()
    }

    /// Those that fit in `room`, in the planner's estimate tokens, in the
    /// writer's order.
    pub(super) fn within(&self, mut room: usize) -> Vec<Value> {
        let mut kept = Vec::new();
        for &(position, tokens) in &self.order {
            if tokens <= room {
                room -= tokens;
                kept.push(position);
            }
        }
        kept.sort_unstable();
        kept.into_iter()
            .filter_map(|position| self.excerpts.get(position).cloned())
            .collect()
    }
}

/// The sources the candidate's blocks and questions cite, by index.
pub(in crate::lessons) fn cited_sources(candidate: &Value) -> BTreeSet<u64> {
    let mut cited = BTreeSet::new();
    for field in ["blocks", "questions"] {
        for item in candidate
            .get(field)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            cited.extend(item.get("sourceIndex").and_then(Value::as_u64));
            for citation in item
                .get("citations")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                cited.extend(citation.get("sourceIndex").and_then(Value::as_u64));
            }
        }
    }
    cited
}
