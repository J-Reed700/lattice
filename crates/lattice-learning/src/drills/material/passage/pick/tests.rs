use super::*;

/// One sentence to a paragraph and one to an explanation, so each paragraph of a source is one place.
const WANTED: usize = 1;

const DAWN: &str = "The tide lifts every harbour boat at dawn.";
const QUAY: &str = "A lamp hangs over the quay.";
const GAUGE: &str = "The tide gauge reads high.";
const LIT: &str = "Every harbour keeps a lamp lit.";
const NOTHING: &str = "Nothing here matters.";

fn source(id: &str, paragraphs: &[&str]) -> LearningSourceDto {
    LearningSourceDto {
        id: id.to_owned(),
        title: format!("Source {id}"),
        url: None,
        excerpt: paragraphs.join("\n\n"),
        acquired_at: 0,
    }
}

/// Two sources whose five places weigh, heaviest first: [`DAWN`], [`GAUGE`], [`LIT`], [`QUAY`], [`NOTHING`].
fn sources() -> Vec<LearningSourceDto> {
    vec![
        source("harbour", &[DAWN, QUAY]),
        source("almanac", &[GAUGE, LIT, NOTHING]),
    ]
}

fn weights() -> HashMap<String, f64> {
    [
        ("tide", 4.0),
        ("harbour", 2.0),
        ("lamp", 1.0),
        ("gauge", 0.5),
    ]
    .into_iter()
    .map(|(word, weight)| (indexed_term(word), weight))
    .collect()
}

/// A page of hits, each the whole of one source, in the order of `sources`.
fn hits(sources: &[LearningSourceDto]) -> Vec<ReferencePassage> {
    sources
        .iter()
        .map(|source| ReferencePassage {
            source_id: source.id.clone(),
            text: source.excerpt.clone(),
            start_byte: 0,
            end_byte: source.excerpt.len(),
            retrieval_kind: "lexical".to_owned(),
            score: 1.0,
        })
        .collect()
}

/// The place of `paragraph`, which is in one of `sources`, as a verdict is keyed.
fn place_of(sources: &[LearningSourceDto], paragraph: &str) -> (String, usize, usize) {
    sources
        .iter()
        .find_map(|source| {
            let start = source.excerpt.find(paragraph)?;
            Some((source.id.clone(), start, start + paragraph.len()))
        })
        .expect("the paragraph is in a source")
}

/// The places taken, in order, by a pick whose check turns down every place it is asked about, starting from the
/// `stored` verdicts and stopping at a place stored as teaching. At every step the spans tracked as each place is turned
/// down are those read back from the verdicts afresh, and the picker, whose places are kept across steps, takes what a
/// picker made afresh with the spans read back takes.
fn taken_in_order(stored: &[(&str, bool)]) -> Vec<String> {
    let sources = sources();
    let weights = weights();
    let hits = hits(&sources);
    let drilled: Vec<SourcePassage> = Vec::new();
    let mut verdicts: HashMap<(String, usize, usize), bool> = stored
        .iter()
        .map(|(paragraph, teaches)| (place_of(&sources, paragraph), *teaches))
        .collect();
    let mut turned_down = turned_down_spans(&verdicts);
    let mut picker = PassagePicker::new(&sources, &weights, &drilled, WANTED);
    let mut taken = Vec::new();
    // Every step but the last turns a new place down, so a pick that skips them ends within a step more than
    // there are places; one that does not would take the same place for ever.
    let places = [DAWN, QUAY, GAUGE, LIT, NOTHING].len();
    loop {
        assert!(
            taken.len() <= places,
            "the pick took {taken:?}: places turned down were taken again"
        );
        let recomputed = turned_down_spans(&verdicts);
        assert_eq!(turned_down, recomputed, "after {taken:?}");
        let best = picker.best_on_page(&hits, &turned_down);
        let afresh = PassagePicker::new(&sources, &weights, &drilled, WANTED)
            .best_on_page(&hits, &recomputed);
        assert_eq!(best, afresh, "after {taken:?}");
        let Some((_, passage)) = best else {
            return taken;
        };
        taken.push(passage.text.clone());
        let place = (passage.version_id, passage.start_byte, passage.end_byte);
        if verdicts.get(&place) == Some(&true) {
            return taken;
        }
        turn_down(&mut verdicts, &mut turned_down, place);
    }
}

#[test]
fn only_the_places_turned_down_are_skipped_by_version() {
    let sources = sources();
    let verdicts: HashMap<(String, usize, usize), bool> = [
        (place_of(&sources, DAWN), false),
        (place_of(&sources, QUAY), true),
        (place_of(&sources, LIT), false),
    ]
    .into_iter()
    .collect();

    let spans = turned_down_spans(&verdicts);

    let span = |paragraph| {
        let (_, start, end) = place_of(&sources, paragraph);
        (start, end)
    };
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(spans["harbour"], HashSet::from([span(DAWN)]));
    assert_eq!(spans["almanac"], HashSet::from([span(LIT)]));
}

#[test]
fn each_place_turned_down_during_the_pick_gives_way_to_the_next_as_a_recount_would() {
    assert_eq!(taken_in_order(&[]), [DAWN, GAUGE, LIT, QUAY, NOTHING]);
}

#[test]
fn places_stored_as_turned_down_are_skipped_and_one_stored_as_teaching_ends_the_pick() {
    assert_eq!(
        taken_in_order(&[(GAUGE, false), (QUAY, true)]),
        [DAWN, LIT, QUAY]
    );
}

#[test]
fn turning_a_place_down_records_the_verdict_and_skips_only_that_span() {
    let sources = sources();
    let mut verdicts = HashMap::from([(place_of(&sources, QUAY), true)]);
    let mut turned_down = turned_down_spans(&verdicts);

    turn_down(&mut verdicts, &mut turned_down, place_of(&sources, DAWN));
    turn_down(&mut verdicts, &mut turned_down, place_of(&sources, GAUGE));

    assert_eq!(verdicts.get(&place_of(&sources, DAWN)), Some(&false));
    assert_eq!(verdicts.get(&place_of(&sources, QUAY)), Some(&true));
    assert_eq!(turned_down, turned_down_spans(&verdicts));
}
