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
/// `stored` verdicts and stopping at a place stored as teaching. At every step the tracker's turned-down spans match a
/// fresh tracker rebuilt from its verdicts, and the picker, whose places are kept across steps, takes what a picker
/// made afresh takes.
fn taken_in_order(stored: &[(&str, bool)]) -> Vec<String> {
    let sources = sources();
    let weights = weights();
    let hits = hits(&sources);
    let drilled: Vec<SourcePassage> = Vec::new();
    let mut verdicts = VerdictTracker::new(
        stored
            .iter()
            .map(|(paragraph, teaches)| (place_of(&sources, paragraph), *teaches))
            .collect(),
    );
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
        let recomputed = VerdictTracker::new(verdicts.verdicts.clone());
        assert_eq!(
            verdicts.turned_down, recomputed.turned_down,
            "after {taken:?}"
        );
        let best = picker.best_on_page(&hits, &verdicts);
        let afresh = PassagePicker::new(&sources, &weights, &drilled, WANTED)
            .best_on_page(&hits, &recomputed);
        assert_eq!(best, afresh, "after {taken:?}");
        let Some((_, passage)) = best else {
            return taken;
        };
        taken.push(passage.text.clone());
        let place = (passage.version_id, passage.start_byte, passage.end_byte);
        if verdicts.is_taught(&place) {
            return taken;
        }
        verdicts.record(place, false);
    }
}

fn drilled_passage(sources: &[LearningSourceDto], paragraph: &str) -> SourcePassage {
    let (version_id, start_byte, end_byte) = place_of(sources, paragraph);
    SourcePassage {
        title: format!("Source {version_id}"),
        version_id,
        start_byte,
        end_byte,
        text: paragraph.to_owned(),
    }
}

#[test]
fn only_the_places_turned_down_are_skipped_by_version() {
    let sources = sources();
    let tracker = VerdictTracker::new(
        [
            (place_of(&sources, DAWN), false),
            (place_of(&sources, QUAY), true),
            (place_of(&sources, LIT), false),
        ]
        .into_iter()
        .collect(),
    );

    let span = |paragraph| {
        let (_, start, end) = place_of(&sources, paragraph);
        (start, end)
    };
    assert_eq!(tracker.turned_down.len(), 2, "{:?}", tracker.turned_down);
    assert_eq!(tracker.turned_down["harbour"], HashSet::from([span(DAWN)]));
    assert_eq!(tracker.turned_down["almanac"], HashSet::from([span(LIT)]));
    let (harbour_id, dawn_start, dawn_end) = place_of(&sources, DAWN);
    let (_, quay_start, quay_end) = place_of(&sources, QUAY);
    assert!(tracker.is_turned_down(&harbour_id, dawn_start, dawn_end));
    assert!(!tracker.is_turned_down(&harbour_id, quay_start, quay_end));
    assert!(tracker.is_taught(&place_of(&sources, QUAY)));
    assert!(!tracker.is_taught(&place_of(&sources, DAWN)));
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
fn recording_verdicts_keeps_turned_down_spans_in_sync() {
    let sources = sources();
    let mut tracker = VerdictTracker::new(HashMap::from([(place_of(&sources, QUAY), true)]));

    tracker.record(place_of(&sources, DAWN), false);
    tracker.record(place_of(&sources, GAUGE), false);

    assert_eq!(
        tracker.verdicts.get(&place_of(&sources, DAWN)),
        Some(&false)
    );
    assert_eq!(tracker.verdicts.get(&place_of(&sources, QUAY)), Some(&true));
    assert_eq!(
        tracker.turned_down,
        VerdictTracker::new(tracker.verdicts.clone()).turned_down
    );

    // Flipping a previously turned-down place back to teaching clears its turned-down span.
    tracker.record(place_of(&sources, DAWN), true);
    assert!(tracker.is_taught(&place_of(&sources, DAWN)));
    assert_eq!(
        tracker.turned_down,
        VerdictTracker::new(tracker.verdicts.clone()).turned_down
    );
    assert!(!tracker.turned_down.contains_key("harbour"));
}

#[test]
fn drilled_passages_yield_to_undrilled_then_order_by_oldest_latest_use() {
    let sources = sources();
    let weights = weights();
    let hits = hits(&sources);
    // DAWN (heaviest) was drilled at index 0 and re-drilled at index 2 (latest = 2);
    // GAUGE (second heaviest) was drilled once at index 1 (latest = 1).
    let drilled = vec![
        drilled_passage(&sources, DAWN),
        drilled_passage(&sources, GAUGE),
        drilled_passage(&sources, DAWN),
    ];
    let mut verdicts = VerdictTracker::new(HashMap::new());
    let mut picker = PassagePicker::new(&sources, &weights, &drilled, WANTED);

    let mut taken = Vec::new();
    while let Some((_, passage)) = picker.best_on_page(&hits, &verdicts) {
        taken.push(passage.text.clone());
        verdicts.record(
            (passage.version_id, passage.start_byte, passage.end_byte),
            false,
        );
    }

    assert_eq!(taken, [LIT, QUAY, NOTHING, GAUGE, DAWN]);
}

#[test]
fn unknown_hit_source_ids_are_skipped() {
    let sources = sources();
    let weights = weights();
    let drilled: Vec<SourcePassage> = Vec::new();
    let verdicts = VerdictTracker::new(HashMap::new());
    let mut picker = PassagePicker::new(&sources, &weights, &drilled, WANTED);

    let unknown = ReferencePassage {
        source_id: "missing-source".to_owned(),
        text: DAWN.to_owned(),
        start_byte: 0,
        end_byte: DAWN.len(),
        retrieval_kind: "lexical".to_owned(),
        score: 10.0,
    };
    assert!(picker
        .best_on_page(std::slice::from_ref(&unknown), &verdicts)
        .is_none());

    let mut mixed = vec![unknown];
    mixed.extend(hits(&sources));
    let (_, passage) = picker
        .best_on_page(&mixed, &verdicts)
        .expect("known hits still yield a candidate");
    assert_eq!(passage.text, DAWN);
}

#[test]
fn widening_hits_across_pages_reuses_cached_entries_alongside_new_hits() {
    let sources = sources();
    let weights = weights();
    let all_hits = hits(&sources);
    let drilled: Vec<SourcePassage> = Vec::new();
    let mut verdicts = VerdictTracker::new(HashMap::new());
    let mut picker = PassagePicker::new(&sources, &weights, &drilled, WANTED);

    // Page 1 covers only "harbour": DAWN is selected and turned down, leaving QUAY cached.
    let page_one = &all_hits[..1];
    let first = picker
        .best_on_page(page_one, &verdicts)
        .expect("page one yields DAWN");
    assert_eq!(first.1.text, DAWN);
    verdicts.record(
        (first.1.version_id, first.1.start_byte, first.1.end_byte),
        false,
    );
    assert!(picker.split.contains_key("harbour"));
    assert!(!picker.split.contains_key("almanac"));

    // Page 2 widens hits to include "almanac" alongside the cached "harbour" entries.
    let mut rest = Vec::new();
    while let Some(best) = picker.best_on_page(&all_hits, &verdicts) {
        let afresh = PassagePicker::new(&sources, &weights, &drilled, WANTED)
            .best_on_page(&all_hits, &verdicts);
        assert_eq!(Some(&best), afresh.as_ref());
        rest.push(best.1.text.clone());
        verdicts.record(
            (best.1.version_id, best.1.start_byte, best.1.end_byte),
            false,
        );
    }

    assert_eq!(rest, [GAUGE, LIT, QUAY, NOTHING]);
    assert!(picker.split.contains_key("harbour"));
    assert!(picker.split.contains_key("almanac"));
}
