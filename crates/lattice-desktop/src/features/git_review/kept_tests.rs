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
        // The oldest of all, but a discussion is anchored to it (never evicted
        // and does not count against `cap`).
        held(1, 10, 1, true, true),
        held(2, 10, 2, false, true),
        held(3, 10, 3, false, true),
        held(4, 10, 4, false, true),
    ];

    assert!(eviction(&versions, 30).is_empty());
    assert_eq!(eviction(&versions, 20), vec![blob(2)]);
    assert_eq!(eviction(&versions, 10), vec![blob(2), blob(3)]);
}

#[test]
fn latest_and_anchored_versions_are_never_evicted_even_past_the_cap() {
    let versions = vec![
        held(1, 10, 5, true, false),
        held_latest(2, 10, 1),
        held(3, 10, 9, false, true),
        held(4, 10, 2, false, true),
    ];

    assert!(eviction(&versions, 20).is_empty());
    assert_eq!(eviction(&versions, 15), vec![blob(4)]);
    assert_eq!(eviction(&versions, 0), vec![blob(4), blob(3)]);
}

#[test]
fn versions_of_one_age_go_in_a_fixed_order() {
    let versions = vec![held(7, 10, 1, false, true), held(3, 10, 1, false, true)];

    assert_eq!(eviction(&versions, 10), vec![blob(3)]);
}

#[test]
fn protected_latest_and_anchored_exceeding_cap_do_not_starve_evictable_rounds() {
    let protected: HashSet<BlobId> = [blob(1), blob(2)].into_iter().collect();
    let versions = vec![
        // Protected non-Git baseline + active round + latest + anchored total 290 B,
        // far exceeding the 100-byte evictable cap. None of them are evicted or count
        // against `cap`.
        held(1, 80, 1, false, false),
        held(2, 80, 2, false, true),
        held_latest(3, 70, 3),
        held(4, 60, 4, true, false),
        // Evictable intermediate-round versions total 90 B (<= 100 B cap).
        held(5, 40, 5, false, true),
        held(6, 50, 6, false, true),
        // Unneeded, non-protected version still drops immediately.
        held(7, 10, 7, false, false),
    ];

    assert_eq!(
        eviction_protecting(&versions, &protected, 100),
        vec![blob(7)]
    );

    // When evictable versions exceed `cap`, only excess evictable versions trim
    // oldest-first until evictable bytes fit within `cap`.
    assert_eq!(
        eviction_protecting(&versions, &protected, 60),
        vec![blob(7), blob(5)]
    );

    // Even at cap = 0, protected, latest, and anchored blobs are never evicted.
    assert_eq!(
        eviction_protecting(&versions, &protected, 0),
        vec![blob(7), blob(5), blob(6)]
    );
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
    fn protected_latest_and_anchored_stay_and_evictable_versions_trim_to_cap(
        entries in prop::collection::vec(
            (1u64..60, any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()),
            0..24,
        ),
        cap in 0u64..400,
    ) {
        let mut protected: HashSet<BlobId> = HashSet::new();
        let versions: Vec<Held> = entries
            .iter()
            .enumerate()
            .map(|(index, (size, anchored, latest, is_protected, needed))| {
                let id = blob(u32::try_from(index).unwrap());
                if *is_protected {
                    protected.insert(id.clone());
                }
                Held {
                    blob: id,
                    size: *size,
                    kept_at: i64::try_from(index).unwrap(),
                    anchored: *anchored,
                    latest: *latest,
                    needed: *needed,
                }
            })
            .collect();

        let dropped = eviction_protecting(&versions, &protected, cap);
        let is_prot = |v: &Held| v.anchored || v.latest || protected.contains(&v.blob);

        let mut unique = dropped.clone();
        unique.sort();
        unique.dedup();
        prop_assert_eq!(unique.len(), dropped.len(), "a version goes once");
        prop_assert!(
            versions
                .iter()
                .filter(|v| is_prot(v))
                .all(|v| !dropped.contains(&v.blob)),
            "protected, latest, and anchored blobs are never evicted"
        );
        prop_assert!(
            versions
                .iter()
                .filter(|v| !is_prot(v) && !v.needed)
                .all(|v| dropped.contains(&v.blob)),
            "unneeded non-protected blobs are always dropped"
        );
        let left: Vec<&Held> = versions
            .iter()
            .filter(|version| !dropped.contains(&version.blob))
            .collect();
        prop_assert!(left.iter().all(|version| is_prot(version) || version.needed));
        let evictable_left_bytes: u64 = left
            .iter()
            .filter(|version| !is_prot(version))
            .map(|version| version.size)
            .sum();
        prop_assert!(
            evictable_left_bytes <= cap,
            "evictable versions fit within cap independently of protected sizes"
        );
        if let Some(last_dropped_evictable) = versions
            .iter()
            .filter(|v| !is_prot(v) && v.needed && dropped.contains(&v.blob))
            .max_by(|a, b| (a.kept_at, a.blob.as_str()).cmp(&(b.kept_at, b.blob.as_str())))
        {
            prop_assert!(
                evictable_left_bytes.saturating_add(last_dropped_evictable.size) > cap,
                "protected sizes must not count against cap or over-evict earlier rounds"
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
