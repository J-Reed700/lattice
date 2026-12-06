//! What a deep dive reads besides its section: the reference passages that
//! bear on it, from the course's saved sources and, when those are thin or the
//! learner named a focus, from a web search that adds to them.

use super::contract::Passage;
use crate::dto::LearningSourceDto;
use crate::lessons::content_verification::research;
use crate::lessons::ready_lesson::{ReadyLesson, ReadySection};
use crate::reference_collection::{
    is_link_directory_stub, ReferenceCollection, ReferencePassage, Scope,
};
use crate::repository::LearningRepository;
use lattice_core::application::ports::{LLMPort, WebServiceTrait};
use lattice_core::application::services::model_contract::packed::Packed;
use lattice_core::application::services::model_contract::shown::{Kind, Picked};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use std::collections::HashSet;
use std::sync::Arc;

/// Fewer saved passages than this and a deep dive researches the web first.
const MIN_SAVED_PASSAGES: usize = 2;

/// The most tokens of reference passages one deep dive reads. Passages come
/// best first, so what the ceiling leaves out is what bears least on the
/// section; without it a large window would fill the request with passages
/// that hardly bear on one section at all.
const MAX_PASSAGE_TOKENS: usize = 2_500;

/// What a passage is titled when the source it came from is not among the
/// course's sources.
const UNTITLED: &str = "Reference";

/// What a deep dive looks for: the section of a course's lesson, centred on
/// the focus the learner named when they did.
pub(super) struct Lookup<'a> {
    pub(super) program_id: &'a str,
    pub(super) lesson: &'a ReadyLesson,
    pub(super) section: &'a ReadySection,
    pub(super) focus: Option<&'a str>,
}

impl Lookup<'_> {
    /// What a search of the course's sources is asked.
    fn query(&self) -> String {
        let (lesson, section) = (&self.lesson.title, &self.section.block.title);
        match self.focus {
            Some(focus) => format!("{lesson} {section} {focus}"),
            None => format!("{lesson} {section}"),
        }
    }

    /// What a web search is asked to find references for.
    fn topic(&self) -> String {
        let (lesson, section) = (&self.lesson.title, &self.section.block.title);
        match self.focus {
            Some(focus) => format!("{lesson}: {section} ({focus})"),
            None => format!("{lesson}: {section} in depth"),
        }
    }
}

/// The sources read first for `section`: those it cites, and those its
/// current deep dive cites, which the deep dive that replaces it keeps what
/// still holds of.
pub(super) fn first_read(section: &ReadySection) -> HashSet<String> {
    section
        .block
        .source_ids
        .iter()
        .chain(section.deep_dive.iter().flat_map(|dive| &dive.source_ids))
        .cloned()
        .collect()
}

/// Where the reference passages come from.
pub(super) struct Evidence<'a> {
    pub(super) database: &'a Database,
    pub(super) llm: &'a dyn LLMPort,
    /// Searched for more references.
    pub(super) web: Arc<dyn WebServiceTrait>,
}

impl Evidence<'_> {
    /// The passages that bear on `lookup`, best first, as many as `room`
    /// tokens hold up to the ceiling. Research that fails for any reason
    /// research does not tolerate fails the deep dive.
    pub(super) async fn passages(
        &self,
        lookup: &Lookup<'_>,
        room: usize,
    ) -> Result<Packed<Passage>> {
        let budget = room.min(MAX_PASSAGE_TOKENS);
        let query = lookup.query();
        let first = first_read(lookup.section);
        let sources = LearningRepository::new(self.database.clone())
            .verification_sources(lookup.program_id)
            .await?;
        let mut references = ReferenceCollection::lexical(&sources)?;
        let mut found = find_passages(self.llm, &references, &first, &query, budget).await?;
        if found.len() < MIN_SAVED_PASSAGES || lookup.focus.is_some() {
            let researched = self.research(&references, lookup, &query).await?;
            if let Some(widened) = researched {
                found = find_passages(self.llm, &widened, &first, &query, budget).await?;
                references = widened;
            }
        }
        Ok(pack(self.llm, &references.sources, &found, budget))
    }

    /// The course's references widened by a web search for `lookup`, when the
    /// search saved references that `references` lack.
    async fn research<'r>(
        &self,
        references: &ReferenceCollection<'r>,
        lookup: &Lookup<'_>,
        query: &str,
    ) -> Result<Option<ReferenceCollection<'r>>> {
        let topic = lookup.topic();
        let queries = [query.to_owned()];
        research::run_with_prior(
            self.database.clone(),
            lookup.program_id.to_owned(),
            lookup.lesson.title.clone(),
            lookup.lesson.prior_knowledge.clone(),
            Some(self.web.clone()),
            research::research_topics(self.llm, references, &[(&topic, &queries)]),
        )
        .await
    }
}

/// The passages of `references` that bear on `query`, best first, those of
/// the sources read first, `first`, before the course's others, as many as
/// `budget` tokens hold.
async fn find_passages(
    llm: &dyn LLMPort,
    references: &ReferenceCollection<'_>,
    first: &HashSet<String>,
    query: &str,
    budget: usize,
) -> Result<Vec<ReferencePassage>> {
    if references.sources.is_empty() {
        return Ok(Vec::new());
    }
    let holds = |found: &[ReferencePassage]| {
        let passages = listed(&references.sources, found);
        passages
            .iter()
            .map(|passage| passage.tokens(llm, passages.len()))
            .sum::<usize>()
            <= budget
    };
    let mut found: Vec<ReferencePassage> = references
        .retrieve_in(query, &Scope::Keys(first.clone()), &holds)
        .await?
        .into_iter()
        .filter(teaches)
        .collect();
    for candidate in references.retrieve_within(query, &holds).await? {
        if teaches(&candidate) && !found.iter().any(|held| held.overlaps(&candidate)) {
            found.push(candidate);
        }
    }
    Ok(found)
}

/// Whether a passage is material to read, not a page of links.
fn teaches(passage: &ReferencePassage) -> bool {
    !is_link_directory_stub(&passage.text)
}

/// `found`, best first, as the passages a request lists: each with the title
/// of the one of `sources` it came from.
fn listed(sources: &[LearningSourceDto], found: &[ReferencePassage]) -> Vec<Passage> {
    found
        .iter()
        .enumerate()
        .map(|(at, passage)| {
            let title = sources
                .iter()
                .find(|source| source.id == passage.source_id)
                .map_or(UNTITLED, |source| source.title.as_str());
            Passage::new(
                at,
                passage.source_id.clone(),
                title.to_owned(),
                passage.text.clone(),
            )
        })
        .collect()
}

/// The passages as material a request packs, the best first, cut at `budget`
/// tokens of the passages as the request lists them.
fn pack(
    llm: &dyn LLMPort,
    sources: &[LearningSourceDto],
    found: &[ReferencePassage],
    budget: usize,
) -> Packed<Passage> {
    let count = found.len();
    Packed::new(listed(sources, found), |passage: &Passage| {
        passage.tokens(llm, count)
    })
    .within(budget)
}

/// The sources a deep dive into `section` rests on: those its current deep
/// dive cites, whose deep dive it replaces and keeps what still holds of, then
/// those of the passages it cites, each once, in that order.
pub(super) fn cited_source_ids(
    section: &ReadySection,
    passages: &Packed<Passage>,
    cites: &[Picked<Passage>],
) -> Vec<String> {
    let kept = section.deep_dive.iter().flat_map(|dive| &dive.source_ids);
    let cited = cites.iter().filter_map(|cite| {
        passages
            .iter()
            .find(|passage| passage.reference() == cite.reference)
            .map(|passage| passage.source_id())
    });
    let mut ids: Vec<String> = Vec::new();
    for id in kept.map(String::as_str).chain(cited) {
        if !ids.iter().any(|held| held == id) {
            ids.push(id.to_owned());
        }
    }
    ids
}

#[cfg(test)]
mod tests;
