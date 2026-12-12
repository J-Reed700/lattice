//! The rule for what a review drops of the versions it kept, and a kept text
//! as the repository port would give it back.

use super::*;
use proptest::prelude::*;

fn blob(seed: u32) -> BlobId {
    BlobId::parse(&format!("{seed:040x}")).unwrap()
}

fn held(seed: u32, size: u64, kept_at: i64, anchored: bool, needed: bool) -> Held {
    Held {
        blob: blob(seed),
        size,
        kept_at,
        anchored,
        needed,
    }
}

#[test]
fn nothing_is_dropped_while_the_review_fits() {
    let versions = vec![
        held(1, 10, 1, false, true),
        held(2, 10, 2, true, false),
        held(3, 10, 3, true, true),
    ];

    assert!(eviction(&versions, 30).is_empty());
}

#[test]
fn a_version_nothing_needs_goes_even_when_there_is_room() {
    let versions = vec![held(1, 10, 1, false, false), held(2, 10, 2, false, true)];

    assert_eq!(eviction(&versions, 1_000), vec![blob(1)]);
}

#[test]
fn over_the_bound_the_oldest_unanchored_version_goes_before_an_anchored_one() {
    let versions = vec![
        // The oldest of all, but a discussion is anchored to it.
        held(1, 10, 1, true, true),
        held(2, 10, 2, false, true),
        held(3, 10, 3, false, true),
        held(4, 10, 4, false, true),
    ];

    assert_eq!(eviction(&versions, 30), vec![blob(2)]);
    assert_eq!(eviction(&versions, 20), vec![blob(2), blob(3)]);
}

#[test]
fn an_anchored_version_goes_only_when_nothing_else_is_left_and_the_oldest_goes_first() {
    let versions = vec![
        held(1, 10, 5, true, true),
        held(2, 10, 1, true, true),
        held(3, 10, 9, false, true),
    ];

    assert_eq!(eviction(&versions, 10), vec![blob(3), blob(2)]);
    assert_eq!(eviction(&versions, 0), vec![blob(3), blob(2), blob(1)]);
}

#[test]
fn versions_of_one_age_go_in_a_fixed_order() {
    let versions = vec![held(7, 10, 1, false, true), held(3, 10, 1, false, true)];

    assert_eq!(eviction(&versions, 10), vec![blob(3)]);
}

proptest! {
    #[test]
    fn what_a_review_keeps_always_fits_and_anchors_outlast_the_rest(
        entries in prop::collection::vec((1u64..60, any::<bool>(), any::<bool>()), 0..24),
        cap in 0u64..400,
    ) {
        let versions: Vec<Held> = entries
            .iter()
            .enumerate()
            .map(|(index, (size, anchored, needed))| {
                held(u32::try_from(index).unwrap(), *size, i64::try_from(index).unwrap(), *anchored, *needed)
            })
            .collect();

        let dropped = eviction(&versions, cap);

        let mut unique = dropped.clone();
        unique.sort();
        unique.dedup();
        prop_assert_eq!(unique.len(), dropped.len(), "a version goes once");
        let left: Vec<&Held> = versions.iter().filter(|version| !dropped.contains(&version.blob)).collect();
        prop_assert!(left.iter().map(|version| version.size).sum::<u64>() <= cap);
        prop_assert!(left.iter().all(|version| version.anchored || version.needed));
        let anchored_went = versions.iter().any(|version| version.anchored && dropped.contains(&version.blob));
        if anchored_went {
            prop_assert!(
                left.iter().all(|version| version.anchored),
                "an anchored version went while one nothing is anchored to stayed"
            );
        }
    }
}

#[test]
fn a_kept_text_reads_as_the_port_gives_it() {
    let mut kept = KeptTexts::default();
    kept.insert(blob(1), "one\r\ntwo\r\n".to_owned());
    kept.insert(blob(2), "one\ntwo\r\nthree".to_owned());
    kept.insert(blob(3), "caf\u{FFFD}\n".to_owned());

    let crlf = kept.file_text(&blob(1)).unwrap();
    assert_eq!(crlf.text.as_deref(), Some("one\r\ntwo\r\n"));
    assert_eq!(crlf.line_ending, LineEnding::CrLf);
    assert_eq!(crlf.line_count, 2);
    assert_eq!(crlf.size, 10);
    assert!(!crlf.binary && !crlf.too_large && !crlf.lossy);
    assert_eq!(crlf.id, blob(1));
    assert_eq!(
        kept.file_text(&blob(2)).unwrap().line_ending,
        LineEnding::Mixed
    );
    assert!(kept.file_text(&blob(3)).unwrap().lossy);
    assert!(kept.file_text(&blob(9)).is_none());
    assert_eq!(kept.len(), 3);
}
