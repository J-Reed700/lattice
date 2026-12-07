//! Packing reference passages into the room a request leaves, and what a deep
//! dive reads first and keeps citing.

use super::*;
use crate::dto::{LearningBlockDto, LearningBlockKind, LearningDeepDiveDto};
use crate::lessons::deepen::contract::{DeepDiveInput, SectionDeepDive};
use crate::lessons::depth_tests::bread;
use crate::reference_collection::item_tokens;
use lattice_core::application::services::model_contract::ask::Answered;
use lattice_core::application::services::model_contract::shown::Scope as Handles;
use lattice_core::application::services::model_contract::test_support::ScriptedModel;

fn almanac() -> LearningSourceDto {
    LearningSourceDto {
        id: "almanac".into(),
        title: "Harbour almanac".into(),
        url: None,
        excerpt: String::new(),
        acquired_at: 1,
    }
}

fn found_in(source_id: &str, texts: &[&str]) -> Vec<ReferencePassage> {
    texts
        .iter()
        .enumerate()
        .map(|(at, text)| ReferencePassage {
            source_id: source_id.into(),
            text: (*text).into(),
            start_byte: at * 100,
            end_byte: at * 100 + text.len(),
            retrieval_kind: "lexical".into(),
            score: 1.0,
        })
        .collect()
}

/// A section on tides that cites `cited`, with a deep dive citing `dive_cites` when there is one.
fn tide_section(cited: &[&str], dive_cites: Option<&[&str]>) -> ReadySection {
    let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    ReadySection {
        block: LearningBlockDto::new(
            LearningBlockKind::Explanation,
            "Why high water comes later".into(),
            "The moon moves on in its orbit.".into(),
            ids(cited),
            vec![],
        ),
        verified: "The moon moves on in its orbit.".into(),
        deep_dive: dive_cites.map(|cites| LearningDeepDiveDto {
            content: "### The lunar day\n\nIt is about fifty minutes longer than a solar day."
                .into(),
            source_ids: ids(cites),
        }),
    }
}

#[test]
fn passages_are_packed_into_the_room_the_request_leaves() {
    let llm = ScriptedModel::new();
    let found = found_in(
        "source",
        &[
            "Treaties after the war redrew the borders of several states.",
            "Reparations were set by a commission that met in the following year.",
            "The assembly debated the clauses over several months of sessions.",
        ],
    );
    let passages = listed(&[], &found);
    let cost = |passage: &Passage| passage.tokens(&llm, found.len());
    let two = cost(&passages[0]) + cost(&passages[1]);

    assert_eq!(pack(&llm, &[], &found, two).len(), 2);
    assert_eq!(pack(&llm, &[], &found, two - 1).len(), 1);
    assert_eq!(pack(&llm, &[], &found, 0).len(), 0);
}

#[tokio::test]
async fn the_passages_packed_take_no_more_than_the_room_as_the_request_lists_them() -> Result<()> {
    let ready = bread().await?.ready().await?;
    let section = ready.section(0)?;
    let llm = ScriptedModel::new();
    let found = found_in(
        "almanac",
        &[
            "High water falls about fifty minutes later each day.",
            "Spring tides follow the new and the full moon by a day or two.",
            "Neap tides come when the sun and the moon pull at right angles.",
        ],
    );
    // What the first two passages' texts take alone, before the request names
    // and titles them: a room that holds the texts but not the listed passages.
    let room: usize = found[..2]
        .iter()
        .map(|passage| item_tokens(&llm, &serde_json::json!(passage.text)))
        .sum();

    let mut input = DeepDiveInput::of(&ready, section, &section.verified, None);
    input.passages = pack(&llm, &[almanac()], &found, room);
    let says = SectionDeepDive::says(&input, &mut Handles::for_question().request())?;
    let task: serde_json::Value = serde_json::from_str(&says.task)?;
    let listed = task["referencePassages"]
        .as_array()
        .expect("the request lists its passages");

    assert!(!listed.is_empty(), "the room holds a passage");
    let listed_tokens: usize = listed
        .iter()
        .map(|passage| item_tokens(&llm, passage))
        .sum();
    assert!(
        listed_tokens <= room,
        "the passages the request lists take {listed_tokens} tokens, past the room's {room}"
    );
    Ok(())
}

#[test]
fn a_passage_keeps_its_text_and_the_source_it_came_from() {
    let llm = ScriptedModel::new();
    let found = found_in(
        "almanac",
        &["High water falls about fifty minutes later each day."],
    );

    let packed = pack(&llm, &[almanac()], &found, usize::MAX);

    let passage = packed.iter().next().expect("one passage");
    assert_eq!(
        passage,
        &Passage::new(
            0,
            "almanac".into(),
            "Harbour almanac".into(),
            "High water falls about fifty minutes later each day.".into(),
        )
    );
}

#[test]
fn the_sources_a_section_and_its_deep_dive_cite_are_read_first() {
    let deepened = tide_section(&["almanac"], Some(&["tide-table", "almanac"]));
    assert_eq!(
        first_read(&deepened),
        HashSet::from(["almanac".to_owned(), "tide-table".to_owned()])
    );

    let first = tide_section(&["almanac"], None);
    assert_eq!(first_read(&first), HashSet::from(["almanac".to_owned()]));
}

#[test]
fn a_deep_dive_that_replaces_another_keeps_the_sources_it_cited_then_adds_its_own() {
    let llm = ScriptedModel::new();
    let found = found_in(
        "almanac",
        &["High water falls about fifty minutes later each day."],
    );
    let passages = pack(&llm, &[almanac()], &found, usize::MAX);
    let listed: Vec<Passage> = passages.iter().cloned().collect();
    let mut handles = Handles::for_question();
    let mut showing = handles.request();
    let shown = showing.show(&listed).unwrap();
    let cited: Vec<Picked<Passage>> = shown
        .iter()
        .map(|(handle, passage)| Picked {
            handle: handle.clone(),
            reference: passage.reference(),
        })
        .collect();

    let replacing = tide_section(&[], Some(&["tide-table"]));
    assert_eq!(
        cited_source_ids(&replacing, &passages, &cited),
        ["tide-table", "almanac"]
    );
    assert_eq!(
        cited_source_ids(&replacing, &passages, &[]),
        ["tide-table"],
        "citing nothing new drops none it cited"
    );
    assert_eq!(
        cited_source_ids(&tide_section(&[], None), &passages, &cited),
        ["almanac"]
    );
}

/// A page that only sends the reader elsewhere, under a subject a deep dive reads.
const TIDE_LINKS: &str = "# Tide resources
* Check out our [tide tables](https://harbour.example.com/tables)
* Review our [tide charts](https://harbour.example.com/charts)
* See our [tide almanac](https://harbour.example.com/almanac)
* Explore our [tide glossary](https://harbour.example.com/glossary)";

/// A passage that teaches the tide.
const TIDE_TEACHING: &str = "The tide rises highest at a spring tide, a day or two after the new and the full moon, when the sun and the moon pull in line.";

fn saved(id: &str, excerpt: &str) -> LearningSourceDto {
    LearningSourceDto {
        id: id.into(),
        title: format!("Source {id}"),
        url: None,
        excerpt: excerpt.into(),
        acquired_at: 1,
    }
}

#[tokio::test]
async fn a_deep_dive_never_reads_a_page_of_links_even_one_its_section_cited() -> Result<()> {
    let references =
        ReferenceCollection::lexical(&[saved("links", TIDE_LINKS), saved("tides", TIDE_TEACHING)])?;
    let llm = ScriptedModel::new();
    let cited_first = HashSet::from(["links".to_string()]);

    let found = find_passages(&llm, &references, &cited_first, "tide", usize::MAX).await?;

    let texts: Vec<&str> = found.iter().map(|passage| passage.text.as_str()).collect();
    assert_eq!(texts, [TIDE_TEACHING]);
    Ok(())
}
