use std::collections::{HashMap, HashSet};

use serde_json::json;

use super::{
    Covered, Gathered, LLMPort, LearningSourceDto, ReferenceCollection, ReferencePassage, Result,
    Topic,
};
use crate::reference_collection::{is_link_directory_stub, item_tokens, PASSAGE_CHARS};
use lattice_core::shared::text::segmentation::{code_fences, is_heading, CodeFence, Span};

/// How far apart, in bytes, two passages of one source may lie and still be
/// sent as one verbatim span, so the prose between them is not cut out.
const MERGE_GAP_BYTES: usize = 400;

/// The heading lines of `doc` outside its code fences, in order, each without
/// its line break.
fn headings(doc: &str) -> Vec<Span> {
    let fences: Vec<Span> = code_fences(doc).iter().map(CodeFence::whole).collect();
    let mut start = 0;
    let mut found = Vec::new();
    for line in doc.split_inclusive('\n') {
        if is_heading(line) && !fences.iter().any(|fence| fence.contains(&start)) {
            found.push(start..start + line.trim_end().len());
        }
        start += line.len();
    }
    found
}

/// One source's passages as its excerpt. Passages that lie within
/// `MERGE_GAP_BYTES` of each other are sent as one verbatim span, and a span
/// that does not open with a heading is led by the heading it sits under,
/// once for each heading. Passages that are not verbatim slices of `doc` are
/// joined as they are.
fn assemble_source_excerpt(doc: &str, passages: &[&ReferencePassage]) -> String {
    let verbatim = !passages.is_empty()
        && passages.iter().all(|passage| {
            doc.get(passage.start_byte..passage.end_byte) == Some(passage.text.as_str())
        });
    if !verbatim {
        return passages
            .iter()
            .map(|passage| passage.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    let mut spans: Vec<Span> = Vec::new();
    for passage in passages {
        match spans.last_mut() {
            Some(span) if passage.start_byte <= span.end.saturating_add(MERGE_GAP_BYTES) => {
                span.end = span.end.max(passage.end_byte);
            }
            _ => spans.push(passage.start_byte..passage.end_byte),
        }
    }
    let headings = headings(doc);
    let mut shown: HashSet<usize> = HashSet::new();
    let mut pieces: Vec<&str> = Vec::new();
    let mut previous_end = 0;
    for mut span in spans {
        let Some(text) = doc.get(span.clone()) else {
            continue;
        };
        let first = span.start + (text.len() - text.trim_start().len());
        let opens_with_heading = headings.iter().any(|heading| heading.contains(&first));
        let above = headings
            .iter()
            .rev()
            .find(|heading| heading.start < span.start);
        if let Some(heading) = above.filter(|_| !opens_with_heading) {
            if shown.insert(heading.start) {
                if span.start - heading.start <= MERGE_GAP_BYTES && heading.start >= previous_end {
                    span.start = heading.start;
                } else if let Some(line) = doc.get(heading.clone()) {
                    pieces.push(line);
                }
            }
        }
        shown.extend(
            headings
                .iter()
                .filter(|heading| span.contains(&heading.start))
                .map(|heading| heading.start),
        );
        if let Some(text) = doc.get(span.clone()) {
            pieces.push(text);
            previous_end = span.end;
        }
    }
    pieces.join("\n\n")
}

/// How many passages each search retrieves: the evidence room shared among
/// every search, in passages of the size retrieval returns. A passage's
/// tokens are measured on the saved text with this model's tokenizer; when
/// the sources hold less text than one passage, the sample's tokens per
/// character are scaled up to a passage.
pub(super) fn depth(
    llm: &dyn LLMPort,
    references: &ReferenceCollection<'_>,
    topics: &[Topic],
    room: usize,
) -> usize {
    let searches: usize = topics.iter().map(|topic| topic.queries.len()).sum();
    (room / (searches.max(1) * passage_tokens(llm, references))).max(1)
}

pub(super) fn passage_tokens(llm: &dyn LLMPort, references: &ReferenceCollection<'_>) -> usize {
    let sample: String = references
        .sources
        .iter()
        .flat_map(|source| source.excerpt.chars())
        .take(PASSAGE_CHARS)
        .collect();
    let characters = sample.chars().count();
    if characters == 0 {
        return 1;
    }
    (llm.count_tokens(&sample) * PASSAGE_CHARS)
        .div_ceil(characters)
        .max(1)
}

/// The index of `passage` in `store`, adding it unless a passage of the same
/// source already spans any of its bytes.
fn intern(store: &mut Vec<ReferencePassage>, passage: ReferencePassage) -> usize {
    if let Some(index) = store.iter().position(|known| known.overlaps(&passage)) {
        return index;
    }
    store.push(passage);
    store.len() - 1
}

/// Run every search of `topic` against all saved references and merge the
/// results by rank, each passage once. A page of links is no evidence, so none
/// is kept: no topic is judged against it and none is packed.
pub(super) async fn retrieve(
    references: &ReferenceCollection<'_>,
    topic: &Topic,
    depth: usize,
    store: &mut Vec<ReferencePassage>,
) -> Result<Vec<usize>> {
    let mut ranked = Vec::new();
    for query in &topic.queries {
        ranked.extend(
            references
                .retrieve(query, depth)
                .await?
                .into_iter()
                .enumerate(),
        );
    }
    // Stable: equal ranks keep the plan's search order.
    ranked.sort_by_key(|(rank, _)| *rank);
    let mut found = Vec::new();
    for (_, passage) in ranked {
        if is_link_directory_stub(&passage.text) {
            continue;
        }
        let index = intern(store, passage);
        if !found.contains(&index) {
            found.push(index);
        }
    }
    Ok(found)
}

/// Fill `room` with passages round-robin across topics, so every topic is
/// represented before any topic gets another passage. Each topic offers the
/// passages judged to cover it first, then its other passages, best first.
/// Returns the passages in the order they were added.
pub(in crate::lessons::generation) fn pack(
    llm: &dyn LLMPort,
    gathered: &Gathered<'_>,
    references: &ReferenceCollection<'_>,
    room: usize,
) -> Vec<usize> {
    let offers: Vec<Vec<usize>> = gathered
        .candidates
        .iter()
        .zip(&gathered.covering)
        .map(|(candidates, covering)| {
            let mut offer: Vec<usize> = candidates
                .iter()
                .filter(|passage| covering.contains(passage))
                .copied()
                .collect();
            for passage in covering.iter().chain(candidates) {
                if !offer.contains(passage) {
                    offer.push(*passage);
                }
            }
            offer
        })
        .collect();
    let mut cursors = vec![0; offers.len()];
    let mut added = Vec::new();
    let mut taken = HashSet::new();
    let mut sources = HashSet::new();
    let mut remaining = room;
    loop {
        let mut offered = false;
        for (offer, cursor) in offers.iter().zip(cursors.iter_mut()) {
            // A topic's turn takes its next passage not already packed.
            while offer.get(*cursor).is_some_and(|p| taken.contains(p)) {
                *cursor += 1;
            }
            let Some(&index) = offer.get(*cursor) else {
                continue;
            };
            *cursor += 1;
            offered = true;
            let Some(passage) = gathered.passages.get(index) else {
                continue;
            };
            let mut cost = item_tokens(llm, &json!(passage.text));
            let new_source = !sources.contains(passage.source_id.as_str());
            if new_source {
                let source = references
                    .sources
                    .iter()
                    .find(|source| source.id == passage.source_id);
                cost += item_tokens(
                    llm,
                    &json!({"sourceIndex":added.len(),"title":source.map(|s| s.title.as_str()),"url":source.and_then(|s| s.url.as_deref()),"excerpt":""}),
                );
            }
            if cost > remaining {
                continue;
            }
            remaining -= cost;
            taken.insert(index);
            if new_source {
                sources.insert(passage.source_id.as_str());
            }
            added.push(index);
        }
        if !offered {
            break;
        }
    }
    added
}

/// The writer's sources and its map of topics to them. Each source's excerpt
/// is its packed passages in document order, as `assemble_source_excerpt`
/// joins them; each topic names the sources whose packed passages were judged
/// to cover it.
pub(in crate::lessons::generation) fn assemble(
    gathered: &Gathered<'_>,
    topics: &[Topic],
    references: &ReferenceCollection<'_>,
    added: &[usize],
) -> (Vec<LearningSourceDto>, Vec<Covered>) {
    let packed: HashSet<usize> = added.iter().copied().collect();
    let passage = |index: &usize| gathered.passages.get(*index);
    let mut order: Vec<&str> = Vec::new();
    for found in added.iter().filter_map(passage) {
        if !order.contains(&found.source_id.as_str()) {
            order.push(found.source_id.as_str());
        }
    }
    let mut sources = Vec::new();
    let mut index_of: HashMap<&str, usize> = HashMap::new();
    for source_id in order {
        let Some(source) = references
            .sources
            .iter()
            .find(|source| source.id == source_id)
        else {
            continue;
        };
        let mut passages: Vec<&ReferencePassage> = added
            .iter()
            .filter_map(passage)
            .filter(|passage| passage.source_id == source_id)
            .collect();
        passages.sort_by_key(|passage| (passage.start_byte, passage.end_byte));
        let excerpt = assemble_source_excerpt(&source.excerpt, &passages);
        index_of.insert(source_id, sources.len());
        sources.push(LearningSourceDto {
            excerpt,
            ..source.clone()
        });
    }
    let map = topics
        .iter()
        .zip(&gathered.covering)
        .map(|(topic, covering)| {
            let mut indexes: Vec<usize> = covering
                .iter()
                .filter(|index| packed.contains(index))
                .filter_map(passage)
                .filter_map(|found| index_of.get(found.source_id.as_str()).copied())
                .collect();
            indexes.sort_unstable();
            indexes.dedup();
            Covered {
                topic: topic.topic.clone(),
                covering_source_indexes: indexes,
            }
        })
        .collect();
    (sources, map)
}
