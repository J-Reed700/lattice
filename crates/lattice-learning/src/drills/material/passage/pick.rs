//! Which passage a drill explains (docs/design/2026-11-07-drills-in-the-course.md section 4): one the course's sources
//! hold for the drill's lesson, found by searching them for the lesson's title, objective and module, widened to whole
//! places (a source's paragraphs, a long one cut into runs of sentences) and sized to hold at least as many sentences
//! as the explanation, so that each sentence of it has something of its own to say. Of the places the first page of
//! hits overlaps, the one no drill of the course was built on that carries the most of the search's term weight
//! comes first, a tie going to the better-ranked hit; once every one was, the one whose latest drill is the oldest.
//! Before the place that comes first is taken, the passage check asks the model whether it teaches the lesson; a place
//! it turns down gives way to the next in the same order, and a verdict stored for the lesson on the same basis is not
//! asked for again. A prepared lesson draws only on the sources its blocks cite.

use super::teaches;
use crate::drills::build::SourcePassage;
use crate::drills::lesson::LessonContext;
use crate::drills::repository;
use crate::dto::LearningSourceDto;
use crate::persistence::now;
use crate::reference_collection::{ReferenceCollection, ReferencePassage};
use crate::source_library::LearningSourceLibraryRepository;
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::text::segmentation::{
    flowed_sentences, Boundaries, Break, Flowed, Span, Strength,
};
use lattice_index::passage_index::indexed_term;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};

/// What the pick came to: the passage, if a place teaches the lesson, and how many places the check was asked about.
pub(super) struct Picked {
    pub(super) passage: Option<SourcePassage>,
    pub(super) asked: usize,
}

/// The passage the next drill of the lesson of `context` explains, sized for an explanation of `wanted` sentences:
/// of the places the page of hits overlaps, the one no drill of the course was built on that carries the most of the
/// search's term weight, or, once every one was, the one whose latest drill is the oldest. The passage check is asked
/// whether that place teaches the lesson, unless a verdict for it is stored on the lesson's current basis; a place it
/// turns down gives way to the next in the same order. The ranking is read a page at a time, deeper only while every
/// passage of the page was drilled or turned down. `passage` is `None` when no place of the lesson's sources teaches
/// it.
pub(super) async fn pick(
    database: &Database,
    llm: &dyn LLMPort,
    context: &LessonContext,
    wanted: u32,
) -> Result<Picked> {
    let owners = repository::source_owners(database, &context.program_id).await?;
    let cited: HashSet<&str> = context
        .cited_versions
        .iter()
        .map(|version| owner_of(&owners, version))
        .collect();
    let sources: Vec<LearningSourceDto> = LearningSourceLibraryRepository::new(database.clone())
        .verification_sources(&context.program_id)
        .await?
        .into_iter()
        .filter(|source| !source.excerpt.trim().is_empty())
        .filter(|source| !context.prepared || cited.contains(owner_of(&owners, &source.id)))
        .collect();
    if sources.is_empty() {
        return Ok(Picked {
            passage: None,
            asked: 0,
        });
    }
    let drilled = repository::drilled_passages(database, &context.program_id).await?;
    let wanted = usize::try_from(wanted).unwrap_or(usize::MAX);
    let collection = ReferenceCollection::lexical(&sources)?;
    let query = context.query();
    let weights = collection.term_weights(&query).await?;
    let basis = teaches::basis(context)?;
    let mut verdicts = VerdictTracker::new(teaches::stored(database, context, &basis).await?);
    let mut picker = PassagePicker::new(&sources, &weights, &drilled, wanted);
    let mut asked = 0;
    let mut depth = FIRST_PAGE;
    let mut hits = collection.retrieve(&query, depth).await?;
    loop {
        let best = picker.best_on_page(&hits, &verdicts);
        let unused = best.as_ref().is_some_and(|(key, _)| key.0.is_none());
        if !unused && hits.len() >= depth {
            depth = depth.saturating_mul(2);
            hits = collection.retrieve(&query, depth).await?;
            continue;
        }
        let Some((_, passage)) = best else {
            return Ok(Picked {
                passage: None,
                asked,
            });
        };
        let place = (
            passage.version_id.clone(),
            passage.start_byte,
            passage.end_byte,
        );
        if verdicts.is_taught(&place) {
            return Ok(Picked {
                passage: Some(passage),
                asked,
            });
        }
        let taught = teaches::ask(llm, context, &passage).await?;
        asked += 1;
        teaches::record(
            database,
            context,
            &passage,
            &basis,
            &taught,
            llm.model_name(),
            now(),
        )
        .await?;
        if taught.teaches {
            return Ok(Picked {
                passage: Some(passage),
                asked,
            });
        }
        verdicts.record(place, false);
    }
}

fn owner_of<'a>(owners: &'a HashMap<String, String>, version: &'a str) -> &'a str {
    owners.get(version).map(String::as_str).unwrap_or(version)
}

/// Passage-check verdicts for a lesson, structurally coupled with the turned-down spans
/// indexed by source version so both stay in sync on every update.
struct VerdictTracker {
    verdicts: HashMap<(String, usize, usize), bool>,
    turned_down: HashMap<String, HashSet<(usize, usize)>>,
}

impl VerdictTracker {
    fn new(verdicts: HashMap<(String, usize, usize), bool>) -> Self {
        let mut turned_down: HashMap<String, HashSet<(usize, usize)>> = HashMap::new();
        for ((version, start, end), teaches) in &verdicts {
            if !teaches {
                turned_down
                    .entry(version.clone())
                    .or_default()
                    .insert((*start, *end));
            }
        }
        Self {
            verdicts,
            turned_down,
        }
    }

    fn is_taught(&self, place: &(String, usize, usize)) -> bool {
        self.verdicts.get(place) == Some(&true)
    }

    fn is_turned_down(&self, version_id: &str, start: usize, end: usize) -> bool {
        self.turned_down
            .get(version_id)
            .is_some_and(|spans| spans.contains(&(start, end)))
    }

    fn record(&mut self, place: (String, usize, usize), teaches: bool) {
        if teaches {
            if let Some(spans) = self.turned_down.get_mut(&place.0) {
                spans.remove(&(place.1, place.2));
                if spans.is_empty() {
                    self.turned_down.remove(&place.0);
                }
            }
        } else {
            self.turned_down
                .entry(place.0.clone())
                .or_default()
                .insert((place.1, place.2));
        }
        self.verdicts.insert(place, teaches);
    }
}

/// How many passages of the ranking the first page holds; each further page doubles it.
const FIRST_PAGE: usize = 16;

/// A weight that orders the heavier first.
#[derive(Clone, Copy, Debug)]
struct Heavier(f64);

impl PartialEq for Heavier {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Heavier {}

impl PartialOrd for Heavier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Heavier {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0)
    }
}

/// A candidate passage's place in the ranking: when a drill last used it (`None` for never), then the term weight its
/// text holds (the heavier the better), its hit's rank and its place's index, the least of which is the best.
type Key = (Option<usize>, Heavier, usize, usize);

/// A place sized into a passage: its byte span in the source and the weight of the search's terms its text holds.
#[derive(Clone, Copy)]
struct Candidate {
    start: usize,
    end: usize,
    weight: f64,
}

/// Caches source splits and candidate spans across pages of hits so each
/// source and place is evaluated at most once per pick.
struct PassagePicker<'a> {
    sources_by_id: HashMap<&'a str, &'a LearningSourceDto>,
    split: HashMap<&'a str, Vec<Span>>,
    made: HashMap<(&'a str, usize), Option<Candidate>>,
    weights: &'a HashMap<String, f64>,
    drilled: &'a [SourcePassage],
    wanted: usize,
}

impl<'a> PassagePicker<'a> {
    fn new(
        sources: &'a [LearningSourceDto],
        weights: &'a HashMap<String, f64>,
        drilled: &'a [SourcePassage],
        wanted: usize,
    ) -> Self {
        let sources_by_id = sources
            .iter()
            .map(|source| (source.id.as_str(), source))
            .collect();
        Self {
            sources_by_id,
            split: HashMap::new(),
            made: HashMap::new(),
            weights,
            drilled,
            wanted,
        }
    }

    /// The best candidate among the places the ranked `hits` overlap, every hit
    /// of the page weighed: of the places no drill used, the one carrying the
    /// most of the search's term weight, a tie going to the better-ranked hit
    /// and then to the lower place. A candidate whose span was turned down in
    /// `verdicts` is skipped.
    fn best_on_page(
        &mut self,
        hits: &[ReferencePassage],
        verdicts: &VerdictTracker,
    ) -> Option<(Key, SourcePassage)> {
        let mut best: Option<(Key, SourcePassage)> = None;
        for (rank, hit) in hits.iter().enumerate() {
            let Some(&source) = self.sources_by_id.get(hit.source_id.as_str()) else {
                continue;
            };
            let spans: &[Span] = self
                .split
                .entry(source.id.as_str())
                .or_insert_with(|| places(&source.excerpt, self.wanted));
            for (index, place) in spans.iter().enumerate() {
                if place.end <= hit.start_byte || hit.end_byte <= place.start {
                    continue;
                }
                let Some(Candidate { start, end, weight }) = *self
                    .made
                    .entry((source.id.as_str(), index))
                    .or_insert_with(|| {
                        candidate_of(&source.excerpt, spans, place, self.wanted, self.weights)
                    })
                else {
                    continue;
                };
                if verdicts.is_turned_down(source.id.as_str(), start, end) {
                    continue;
                }
                let latest_use = self
                    .drilled
                    .iter()
                    .enumerate()
                    .filter(|(_, passage)| {
                        passage.version_id == source.id
                            && passage.start_byte < end
                            && start < passage.end_byte
                    })
                    .map(|(position, _)| position)
                    .max();
                let key = (latest_use, Heavier(weight), rank, index);
                if best.as_ref().is_some_and(|(held, _)| *held <= key) {
                    continue;
                }
                let Some(text) = source.excerpt.get(start..end) else {
                    continue;
                };
                best = Some((
                    key,
                    SourcePassage {
                        version_id: source.id.clone(),
                        start_byte: start,
                        end_byte: end,
                        title: source.title.clone(),
                        text: text.to_owned(),
                    },
                ));
            }
        }
        best
    }
}

/// The passage `place` of `text`, whose places are `places`, is sized into, with the weight of the terms of `weights`
/// its text holds.
fn candidate_of(
    text: &str,
    places: &[Span],
    place: &Span,
    wanted: usize,
    weights: &HashMap<String, f64>,
) -> Option<Candidate> {
    let (start, end) = sized(text, places, place.start, place.end, wanted)?;
    let weight = weight_of(text.get(start..end)?, weights);
    Some(Candidate { start, end, weight })
}

/// The summed weight of the distinct terms of `weights` that `text` holds, its words read as the index reads them.
fn weight_of(text: &str, weights: &HashMap<String, f64>) -> f64 {
    if weights.is_empty() {
        return 0.0;
    }
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(indexed_term)
        .collect::<BTreeSet<_>>()
        .iter()
        .filter_map(|term| weights.get(term))
        .sum()
}

/// The places of `text`: its paragraphs, a paragraph of at least twice `wanted` sentences cut into runs of at least
/// `wanted`. Text is read as flowed: a line break that only wraps a line is no break, so each piece between breaks is a
/// sentence or a block, and a run starts where a sentence or a block starts; the last run takes the pieces left over.
/// The places tile `text`.
fn places(text: &str, wanted: usize) -> Vec<Span> {
    let mut places = Vec::new();
    if text.is_empty() {
        return places;
    }
    let mut start = 0;
    let mut inner: Vec<Break> = Vec::new();
    for cut in Flowed
        .breaks(text)
        .into_iter()
        .filter(|cut| cut.strength >= Strength::Sentence)
    {
        if cut.strength >= Strength::Paragraph {
            runs_of(text, start..cut.at, &inner, wanted, &mut places);
            inner.clear();
            start = cut.at;
        } else {
            inner.push(cut);
        }
    }
    runs_of(text, start..text.len(), &inner, wanted, &mut places);
    places
}

/// The runs of the paragraph `paragraph` of `text`, whose breaks of at least `Sentence` strength are `inner`, pushed
/// onto `out`.
fn runs_of(text: &str, paragraph: Span, inner: &[Break], wanted: usize, out: &mut Vec<Span>) {
    let ends = inner
        .iter()
        .map(|cut| cut.at)
        .chain(std::iter::once(paragraph.end));
    let mut from = paragraph.start;
    let filled: Vec<bool> = ends
        .map(|to| {
            let piece = text.get(from..to);
            from = to;
            piece.is_some_and(|piece| !piece.trim().is_empty())
        })
        .collect();
    let mut left = filled.iter().filter(|filled| **filled).count();
    let mut before = 0usize;
    let mut run = paragraph.start;
    for (cut, filled) in inner.iter().zip(&filled) {
        if *filled {
            before += 1;
            left = left.saturating_sub(1);
        }
        if wanted > 0 && before >= wanted && left >= wanted {
            out.push(run..cut.at);
            run = cut.at;
            before = 0;
        }
    }
    out.push(run..paragraph.end);
}

/// The passage of `text`, whose places are `places`, around `start..end`: the whole places it touches, then the places
/// after them and, at the end of the text, before them, until the passage holds `wanted` sentences or the whole text;
/// trimmed of the space at its ends. `None` when there is nothing but space there.
fn sized(
    text: &str,
    places: &[Span],
    start: usize,
    end: usize,
    wanted: usize,
) -> Option<(usize, usize)> {
    let mut first = places.iter().position(|place| place.end > start)?;
    let mut last = places
        .iter()
        .rposition(|place| place.start < end.max(start.saturating_add(1)))?
        .max(first);
    let span = |first: usize, last: usize| -> Option<(usize, usize)> {
        Some((places.get(first)?.start, places.get(last)?.end))
    };
    loop {
        let (from, to) = span(first, last)?;
        if flowed_sentences(text.get(from..to)?).len() >= wanted {
            break;
        }
        if last + 1 < places.len() {
            last += 1;
        } else if first > 0 {
            first -= 1;
        } else {
            break;
        }
    }
    let (from, to) = span(first, last)?;
    let piece = text.get(from..to)?;
    let trimmed = piece.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lead = piece.len() - piece.trim_start().len();
    Some((from + lead, from + lead + trimmed.len()))
}

#[cfg(test)]
mod tests;
