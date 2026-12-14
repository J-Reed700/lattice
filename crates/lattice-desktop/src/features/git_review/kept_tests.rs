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
        latest: false,
        needed,
    }
}

fn held_latest(seed: u32, size: u64, kept_at: i64) -> Held {
    Held {
        blob: blob(seed),
        size,
        kept_at,
        anchored: false,
        latest: true,
        needed: true,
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
fn latest_and_anchored_versions_are_never_evicted_even_past_the_cap() {
    let versions = vec![
        held(1, 10, 5, true, false),
        held_latest(2, 10, 1),
        held(3, 10, 9, false, true),
        held(4, 10, 2, false, true),
    ];

    assert_eq!(eviction(&versions, 25), vec![blob(4), blob(3)]);
    assert_eq!(eviction(&versions, 0), vec![blob(4), blob(3)]);
}

#[test]
fn versions_of_one_age_go_in_a_fixed_order() {
    let versions = vec![held(7, 10, 1, false, true), held(3, 10, 1, false, true)];

    assert_eq!(eviction(&versions, 10), vec![blob(3)]);
}

#[test]
fn blob_max_bytes_matches_editor_text_ceiling() {
    assert_eq!(
        BLOB_MAX_BYTES,
        lattice_core::domain::file_edit::MAX_TEXT_BYTES as u64
    );
}

proptest! {
    #[test]
    fn latest_and_anchored_stay_and_evictable_versions_trim_to_cap(
        entries in prop::collection::vec((1u64..60, any::<bool>(), any::<bool>(), any::<bool>()), 0..24),
        cap in 0u64..400,
    ) {
        let versions: Vec<Held> = entries
            .iter()
            .enumerate()
            .map(|(index, (size, anchored, latest, needed))| Held {
                blob: blob(u32::try_from(index).unwrap()),
                size: *size,
                kept_at: i64::try_from(index).unwrap(),
                anchored: *anchored,
                latest: *latest,
                needed: *needed,
            })
            .collect();

        let dropped = eviction(&versions, cap);

        let mut unique = dropped.clone();
        unique.sort();
        unique.dedup();
        prop_assert_eq!(unique.len(), dropped.len(), "a version goes once");
        prop_assert!(
            versions
                .iter()
                .filter(|v| v.anchored || v.latest)
                .all(|v| !dropped.contains(&v.blob)),
            "latest and anchored blobs are never evicted"
        );
        let left: Vec<&Held> = versions.iter().filter(|version| !dropped.contains(&version.blob)).collect();
        prop_assert!(left.iter().all(|version| version.anchored || version.latest || version.needed));
        let left_bytes: u64 = left.iter().map(|version| version.size).sum();
        if left_bytes > cap {
            prop_assert!(
                left.iter().all(|version| version.anchored || version.latest),
                "only protected latest/anchored versions may exceed cap"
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
