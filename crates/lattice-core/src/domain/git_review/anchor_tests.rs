//! Anchoring (design §7.1): capturing, following the code to a new snapshot,
//! storing the result, and the property tests the design names.
//!
//! The real line diff lives in `lattice-git`, which the domain must not know,
//! so the tests carry a small exact one (`exact_map`).

use super::anchor::{
    apply, capture, reanchor, Anchor, AnchorStatus, NewVersion, Reanchored, ANCHOR_CONTEXT_LINES,
};
use super::error::GitReviewError;
use super::ids::{BlobId, SnapshotId};
use super::lines::{text_lines, LineChange, LineMap, LineRun, LineSpan, Side};
use super::path::RepoPath;
use proptest::prelude::*;

fn snapshot(n: u32) -> SnapshotId {
    SnapshotId::parse(&format!("snap-{n}")).unwrap()
}

fn blob(n: u8) -> BlobId {
    BlobId::parse(&format!("{n:02x}").repeat(20)).unwrap()
}

fn path(value: &str) -> RepoPath {
    RepoPath::parse(value).unwrap()
}

fn span(start: u32, count: u32) -> LineSpan {
    LineSpan::new(start, count).unwrap()
}

fn present<'a>(
    path: &'a RepoPath,
    blob: Option<&'a BlobId>,
    text: Option<&'a str>,
) -> NewVersion<'a> {
    NewVersion::Present { path, blob, text }
}

/// Lines `l1 ..= l<n>`.
fn numbered(n: u32) -> Vec<String> {
    (1..=n).map(|i| format!("l{i}")).collect()
}

fn join(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

fn lines_of(text: &str) -> Vec<&str> {
    text_lines(text).collect()
}

/// An anchor on lines `start .. start + count` of `text`, in snapshot 1.
fn anchor_in(text: &str, start: u32, count: u32, blob: Option<BlobId>) -> Anchor {
    capture(
        snapshot(1),
        Side::Head,
        path("src/a.rs"),
        span(start, count),
        blob,
        text,
    )
    .unwrap()
}

/// The exact line map between two texts: an ordinary longest-common-
/// subsequence diff, as `lattice-git` computes with `DiffOptions::EXACT`.
fn exact_map(old: &str, new: &str) -> LineMap {
    let old = lines_of(old);
    let new = lines_of(new);
    let (n, m) = (old.len(), new.len());
    // table[i][j]: the longest common subsequence of old[i..] and new[j..].
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if old[i] == new[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let change = |old_from: usize, old_to: usize, new_from: usize, new_to: usize| LineChange {
        old: span(
            u32::try_from(old_from).unwrap() + 1,
            u32::try_from(old_to - old_from).unwrap(),
        ),
        new: span(
            u32::try_from(new_from).unwrap() + 1,
            u32::try_from(new_to - new_from).unwrap(),
        ),
        inline: Vec::new(),
    };
    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut gap_i, mut gap_j) = (0, 0);
    while i < n && j < m {
        if old[i] == new[j] {
            if i > gap_i || j > gap_j {
                changes.push(change(gap_i, i, gap_j, j));
            }
            i += 1;
            j += 1;
            gap_i = i;
            gap_j = j;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    if n > gap_i || m > gap_j {
        changes.push(change(gap_i, n, gap_j, m));
    }
    LineMap::from_changes(
        &changes,
        u32::try_from(n).unwrap(),
        u32::try_from(m).unwrap(),
    )
    .unwrap()
}

// ---- the test diff itself ----------------------------------------------------

#[test]
fn the_test_diff_maps_the_lines_that_survive() {
    // a b c d e  ->  a X c d Y Z e
    let map = exact_map("a\nb\nc\nd\ne\n", "a\nX\nc\nd\nY\nZ\ne\n");
    let mapped: Vec<Option<u32>> = (1..=5).map(|line| map.new_line(line)).collect();
    assert_eq!(mapped, vec![Some(1), None, Some(3), Some(4), Some(7)]);
    assert!(exact_map("", "").runs().is_empty());
    assert_eq!(
        exact_map("a\nb\n", "a\nb\n").runs(),
        &[LineRun {
            old_start: 1,
            new_start: 1,
            len: 2
        }]
    );
}

// ---- capture -------------------------------------------------------------------

#[test]
fn capture_keeps_the_lines_and_three_lines_of_context_each_way() {
    let text = join(&numbered(10));
    let anchor = anchor_in(&text, 5, 2, Some(blob(1)));
    assert_eq!(anchor.text, ["l5", "l6"]);
    assert_eq!(anchor.before, ["l2", "l3", "l4"]);
    assert_eq!(anchor.after, ["l7", "l8", "l9"]);
    assert_eq!(anchor.lines, span(5, 2));
    assert_eq!(anchor.blob, Some(blob(1)));
    assert_eq!(anchor.side, Side::Head);
    assert_eq!(anchor.path, path("src/a.rs"));
    assert_eq!(anchor.snapshot_id, snapshot(1));
    assert_eq!(ANCHOR_CONTEXT_LINES, 3);
    assert_eq!(anchor.validate(), Ok(()));
}

#[test]
fn context_is_clipped_at_the_edges_of_the_file() {
    let text = join(&numbered(10));
    let top = anchor_in(&text, 2, 1, None);
    assert_eq!(top.before, ["l1"]);
    assert_eq!(top.after, ["l3", "l4", "l5"]);
    let first = anchor_in(&text, 1, 1, None);
    assert!(first.before.is_empty());
    assert_eq!(first.after, ["l2", "l3", "l4"]);
    let bottom = anchor_in(&text, 9, 2, None);
    assert_eq!(bottom.before, ["l6", "l7", "l8"]);
    assert!(bottom.after.is_empty());
    let last = anchor_in(&text, 10, 1, None);
    assert_eq!(last.after, Vec::<String>::new());
    let all = anchor_in(&text, 1, 10, None);
    assert_eq!(all.text.len(), 10);
    assert!(all.before.is_empty() && all.after.is_empty());
    for anchor in [top, first, bottom, last, all] {
        assert_eq!(anchor.validate(), Ok(()));
    }
}

#[test]
fn capture_counts_lines_as_text_lines_does() {
    // No final newline: still the same two lines.
    let bare = anchor_in("a\nb", 2, 1, None);
    assert_eq!(bare.text, ["b"]);
    assert_eq!(bare.before, ["a"]);
    // A CRLF terminator is not part of the line; a lone CR is.
    let crlf = anchor_in("a\r\nb\r\nc\r\n", 2, 2, None);
    assert_eq!(crlf.text, ["b", "c"]);
    assert_eq!(crlf.before, ["a"]);
    let lone = anchor_in("a\rb\nc\n", 1, 1, None);
    assert_eq!(lone.text, ["a\rb"]);
    // A final empty line is a line only when a terminator precedes more text.
    let blank_end = anchor_in("a\n\n", 2, 1, None);
    assert_eq!(blank_end.text, [""]);
    assert!(capture(
        snapshot(1),
        Side::Head,
        path("a"),
        span(3, 1),
        None,
        "a\n\n"
    )
    .is_err());
}

#[test]
fn an_unterminated_last_line_keeps_a_trailing_carriage_return_in_its_quote() {
    // Only a `\r` before a `\n` is a terminator.
    let unterminated = anchor_in("a\nb\r", 2, 1, None);
    assert_eq!(unterminated.text, ["b\r"]);
    assert_eq!(unterminated.before, ["a"]);
    let terminated = anchor_in("a\nb\r\n", 2, 1, None);
    assert_eq!(terminated.text, ["b"]);
    assert_eq!(anchor_in("a\r", 1, 1, None).text, ["a\r"]);
    assert_eq!(anchor_in("a\r\n", 1, 1, None).text, ["a"]);
}

#[test]
fn a_single_line_file_can_be_anchored_on_its_one_line() {
    let anchor = anchor_in("only", 1, 1, None);
    assert_eq!(anchor.text, ["only"]);
    assert!(anchor.before.is_empty() && anchor.after.is_empty());
}

#[test]
fn capture_refuses_a_span_with_no_lines() {
    let err = capture(
        snapshot(1),
        Side::Head,
        path("a.rs"),
        span(3, 0),
        None,
        "a\nb\nc\nd\n",
    )
    .unwrap_err();
    assert!(matches!(err, GitReviewError::InvalidAnchor(_)));
    assert!(err.to_string().contains("at least one line"));
}

#[test]
fn capture_refuses_lines_past_the_end_and_says_where_the_file_ends() {
    let text = join(&numbered(10));
    for (start, count) in [(11, 1), (10, 2), (8, 5), (1, 11), (u32::MAX - 1, 1)] {
        let err = capture(
            snapshot(1),
            Side::Head,
            path("src/a.rs"),
            span(start, count),
            None,
            &text,
        )
        .unwrap_err();
        assert!(
            matches!(err, GitReviewError::InvalidAnchor(_)),
            "{start}+{count}"
        );
        assert!(err.to_string().contains("src/a.rs has 10 lines"), "{err}");
    }
    let err = capture(
        snapshot(1),
        Side::Head,
        path("src/a.rs"),
        span(9, 3),
        None,
        &text,
    )
    .unwrap_err();
    assert!(err.to_string().contains("lines 9-11"), "{err}");
    let err = capture(
        snapshot(1),
        Side::Head,
        path("src/a.rs"),
        span(11, 1),
        None,
        &text,
    )
    .unwrap_err();
    assert!(err.to_string().contains("line 11 can't"), "{err}");
}

#[test]
fn nothing_can_be_anchored_in_an_empty_file() {
    let err = capture(
        snapshot(1),
        Side::Head,
        path("empty.txt"),
        span(1, 1),
        None,
        "",
    )
    .unwrap_err();
    assert!(err.to_string().contains("empty.txt has no lines"), "{err}");
    // A lone newline is one empty line, and that line can be anchored.
    assert_eq!(anchor_in("\n", 1, 1, None).text, [""]);
}

#[test]
fn validate_catches_anchors_that_do_not_hold_together() {
    let good = anchor_in(&join(&numbered(10)), 4, 2, None);
    let mut short = good.clone();
    short.text.pop();
    assert!(short.validate().is_err());
    let mut crowded = good.clone();
    crowded.before = numbered(ANCHOR_CONTEXT_LINES as u32 + 1);
    assert!(crowded.validate().is_err());
    let mut crowded = good.clone();
    crowded.after = numbered(ANCHOR_CONTEXT_LINES as u32 + 1);
    assert!(crowded.validate().is_err());
    let mut empty = good;
    empty.lines = span(4, 0);
    empty.text.clear();
    assert!(empty.validate().is_err());
}

// ---- reanchor: rules 1 and 3 -----------------------------------------------------

#[test]
fn an_unchanged_blob_is_the_same_whatever_else_is_known() {
    let text = join(&numbered(10));
    let anchor = anchor_in(&text, 4, 2, Some(blob(1)));
    let p = path("src/a.rs");
    let b = blob(1);
    // No text, no old text, no map: the blob alone decides.
    assert_eq!(
        reanchor(&anchor, None, present(&p, Some(&b), None), None),
        Reanchored::Same
    );
    // Even a map that says otherwise.
    assert_eq!(
        reanchor(
            &anchor,
            Some(&text),
            present(&p, Some(&b), Some("different\n")),
            Some(&LineMap::default())
        ),
        Reanchored::Same
    );
}

#[test]
fn same_needs_both_blobs_known_and_equal() {
    let text = join(&numbered(10));
    let p = path("src/a.rs");
    let b = blob(1);
    // The anchor's side has no blob (a worktree version git doesn't keep).
    let unkept = anchor_in(&text, 4, 2, None);
    assert_ne!(
        reanchor(&unkept, None, present(&p, Some(&b), Some(&text)), None),
        Reanchored::Same
    );
    // The new version has none.
    let kept = anchor_in(&text, 4, 2, Some(blob(1)));
    assert_ne!(
        reanchor(&kept, None, present(&p, None, Some(&text)), None),
        Reanchored::Same
    );
    // Neither has one: two unknowns are not equal.
    assert_ne!(
        reanchor(&unkept, None, present(&p, None, Some(&text)), None),
        Reanchored::Same
    );
    // Different blobs of the same text are not "the same" either; the lines
    // are found, at the same place.
    let other = blob(2);
    assert_eq!(
        reanchor(&kept, None, present(&p, Some(&other), Some(&text)), None),
        Reanchored::Moved(span(4, 2))
    );
}

#[test]
fn a_file_that_left_the_change_set_is_gone() {
    let anchor = anchor_in(&join(&numbered(10)), 4, 2, Some(blob(1)));
    assert_eq!(
        reanchor(&anchor, Some("x\n"), NewVersion::Gone, None),
        Reanchored::FileGone
    );
    assert_eq!(
        reanchor(
            &anchor,
            None,
            NewVersion::Gone,
            Some(&LineMap::identity(10))
        ),
        Reanchored::FileGone
    );
}

// ---- reanchor: rule 4, the line map ------------------------------------------------

/// Anchor `l4 l5` of ten lines, then re-anchor it against `new_lines`.
fn through_the_map(new_lines: &[String]) -> Reanchored {
    let old = join(&numbered(10));
    let new = join(new_lines);
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (p, b) = (path("src/a.rs"), blob(2));
    reanchor(
        &anchor,
        Some(&old),
        present(&p, Some(&b), Some(&new)),
        Some(&exact_map(&old, &new)),
    )
}

fn outdated() -> Reanchored {
    Reanchored::Outdated {
        last_seen: span(4, 2),
    }
}

#[test]
fn lines_pushed_down_or_up_move_with_the_code() {
    let mut pushed = vec!["new1".to_owned(), "new2".to_owned()];
    pushed.extend(numbered(10));
    assert_eq!(through_the_map(&pushed), Reanchored::Moved(span(6, 2)));

    let pulled = numbered(10).split_off(2); // l3 ..= l10
    assert_eq!(through_the_map(&pulled), Reanchored::Moved(span(2, 2)));
}

#[test]
fn a_changed_text_with_the_anchored_lines_untouched_moves_with_them() {
    let mut new = numbered(10);
    new[0] = "head changed".to_owned();
    new[9] = "tail changed".to_owned();
    new.insert(6, "inserted below".to_owned());
    assert_eq!(through_the_map(&new), Reanchored::Moved(span(4, 2)));
}

#[test]
fn lines_changed_right_beside_the_anchor_do_not_disturb_it() {
    let mut new = numbered(10);
    new[2] = "l3 changed".to_owned();
    new[5] = "l6 changed".to_owned();
    assert_eq!(through_the_map(&new), Reanchored::Moved(span(4, 2)));
}

#[test]
fn a_changed_anchored_line_makes_the_anchor_outdated() {
    let mut new = numbered(10);
    new[4] = "l5 changed".to_owned();
    assert_eq!(through_the_map(&new), outdated());
    new = numbered(10);
    new[3] = "l4 changed".to_owned();
    assert_eq!(through_the_map(&new), outdated());
}

#[test]
fn a_deleted_anchored_line_makes_the_anchor_outdated() {
    let mut new = numbered(10);
    new.remove(4);
    assert_eq!(through_the_map(&new), outdated());
    let mut gone = numbered(10);
    gone.retain(|line| line != "l4" && line != "l5");
    assert_eq!(through_the_map(&gone), outdated());
}

#[test]
fn a_line_inserted_between_the_anchored_lines_breaks_the_anchor() {
    let mut new = numbered(10);
    new.insert(4, "squeezed in".to_owned());
    assert_eq!(through_the_map(&new), outdated());
}

#[test]
fn lines_that_map_but_not_side_by_side_are_outdated() {
    let old = "a\nb\nc\n";
    let new = "a\nx\ny\nz\nb\nc\n";
    let anchor = anchor_in(old, 1, 2, Some(blob(1)));
    let (p, b) = (path("a.txt"), blob(2));
    // a -> 1 and b -> 5: both survive, but no longer together.
    let map = LineMap::from_runs(vec![
        LineRun {
            old_start: 1,
            new_start: 1,
            len: 1,
        },
        LineRun {
            old_start: 2,
            new_start: 5,
            len: 2,
        },
    ])
    .unwrap();
    assert_eq!(
        reanchor(
            &anchor,
            Some(old),
            present(&p, Some(&b), Some(new)),
            Some(&map)
        ),
        Reanchored::Outdated {
            last_seen: span(1, 2)
        }
    );
}

#[test]
fn a_map_that_lets_a_changed_line_through_is_not_trusted() {
    // An identity map claims every line is unchanged, but `b` gained
    // whitespace. Moving the anchor there would quote text the user never saw.
    let old = "a\nb\nc\n";
    let new = "a\nb  \nc\n";
    let anchor = anchor_in(old, 2, 1, Some(blob(1)));
    let (p, b) = (path("a.txt"), blob(2));
    assert_eq!(
        reanchor(
            &anchor,
            Some(old),
            present(&p, Some(&b), Some(new)),
            Some(&LineMap::identity(3))
        ),
        Reanchored::Outdated {
            last_seen: span(2, 1)
        }
    );
}

#[test]
fn a_map_that_stops_short_of_the_new_text_is_outdated_not_a_panic() {
    let old = "a\nb\nc\nd\n";
    let anchor = anchor_in(old, 3, 2, Some(blob(1)));
    let (p, b) = (path("a.txt"), blob(2));
    // The map says c, d are lines 3 and 4; the new text has only two lines.
    assert_eq!(
        reanchor(
            &anchor,
            Some(old),
            present(&p, Some(&b), Some("a\nb\n")),
            Some(&LineMap::identity(4))
        ),
        Reanchored::Outdated {
            last_seen: span(3, 2)
        }
    );
}

#[test]
fn an_anchor_on_the_last_line_follows_a_file_that_gained_a_final_newline_only() {
    let old = "a\nb";
    let new = "a\nb\n";
    let anchor = anchor_in(old, 2, 1, Some(blob(1)));
    let (p, b) = (path("a.txt"), blob(2));
    assert_eq!(
        reanchor(
            &anchor,
            Some(old),
            present(&p, Some(&b), Some(new)),
            Some(&exact_map(old, new))
        ),
        Reanchored::Moved(span(2, 1))
    );
}

#[test]
fn a_new_version_with_no_text_cannot_hold_the_lines() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (p, b) = (path("src/a.rs"), blob(2));
    for map in [None, Some(&LineMap::identity(10))] {
        assert_eq!(
            reanchor(&anchor, Some(&old), present(&p, Some(&b), None), map),
            outdated()
        );
    }
}

#[test]
fn a_rename_is_followed_when_the_file_is_passed_under_its_new_path() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let renamed = path("src/b.rs");
    let b = blob(2);
    let mut new = numbered(10);
    new.insert(0, "header".to_owned());
    let new = join(&new);
    assert_eq!(
        reanchor(
            &anchor,
            Some(&old),
            present(&renamed, Some(&b), Some(&new)),
            Some(&exact_map(&old, &new))
        ),
        Reanchored::Moved(span(5, 2))
    );
}

// ---- reanchor: rule 5, no old text ------------------------------------------------

fn by_text(anchor: &Anchor, new: &str) -> Reanchored {
    let (p, b) = (path("src/a.rs"), blob(2));
    reanchor(anchor, None, present(&p, Some(&b), Some(new)), None)
}

/// Anchor `X Y`, framed by `p1 p2 p3` and `q1 q2 q3`, on lines 4 and 5 of:
/// `p1 p2 p3 X Y q1 q2 q3 r1`.
fn framed_anchor() -> Anchor {
    let old = "p1\np2\np3\nX\nY\nq1\nq2\nq3\nr1\n";
    let anchor = anchor_in(old, 4, 2, Some(blob(1)));
    assert_eq!(anchor.before, ["p1", "p2", "p3"]);
    assert_eq!(anchor.after, ["q1", "q2", "q3"]);
    anchor
}

#[test]
fn without_the_old_text_the_framed_lines_are_found_where_they_moved() {
    let new = "n1\nn2\np1\np2\np3\nX\nY\nq1\nq2\nq3\nr1\n";
    assert_eq!(
        by_text(&framed_anchor(), new),
        Reanchored::Moved(span(6, 2))
    );
}

#[test]
fn without_the_old_text_the_lines_alone_are_found_when_their_frame_changed() {
    let new = "a\nX\nY\nb\n";
    assert_eq!(
        by_text(&framed_anchor(), new),
        Reanchored::Moved(span(2, 2))
    );
}

#[test]
fn a_repeated_text_is_told_apart_by_its_frame() {
    // The anchored lines occur twice; only the second copy has the old frame.
    let new = "z1\nz2\nz3\nX\nY\nz4\nz5\nz6\np1\np2\np3\nX\nY\nq1\nq2\nq3\n";
    assert_eq!(
        by_text(&framed_anchor(), new),
        Reanchored::Moved(span(12, 2))
    );
}

#[test]
fn a_repeated_text_with_no_matching_frame_is_outdated() {
    let new = "z1\nz2\nz3\nX\nY\nz4\nz5\nz6\nw1\nw2\nw3\nX\nY\nw4\nw5\nw6\n";
    assert_eq!(
        by_text(&framed_anchor(), new),
        Reanchored::Outdated {
            last_seen: span(4, 2)
        }
    );
}

#[test]
fn a_frame_that_matches_twice_is_not_a_unique_match() {
    let twice = "p1\np2\np3\nX\nY\nq1\nq2\nq3\nmid\np1\np2\np3\nX\nY\nq1\nq2\nq3\n";
    assert_eq!(
        by_text(&framed_anchor(), twice),
        Reanchored::Outdated {
            last_seen: span(4, 2)
        }
    );
}

#[test]
fn overlapping_copies_count_as_separate_matches() {
    let old = "a\nx\nx\nb\n";
    let anchor = anchor_in(old, 2, 2, Some(blob(1)));
    assert_eq!(
        by_text(&anchor, "x\nx\nx\n"),
        Reanchored::Outdated {
            last_seen: span(2, 2)
        }
    );
}

#[test]
fn without_the_old_text_changed_or_missing_lines_are_outdated() {
    for new in ["p1\np2\np3\nX\nchanged\nq1\n", "nothing in common\n", ""] {
        assert_eq!(
            by_text(&framed_anchor(), new),
            Reanchored::Outdated {
                last_seen: span(4, 2)
            },
            "{new:?}"
        );
    }
}

#[test]
fn an_anchor_at_the_top_of_a_file_has_no_frame_above_to_match() {
    let old = "X\nY\nq1\nq2\nq3\nq4\n";
    let anchor = anchor_in(old, 1, 2, Some(blob(1)));
    assert!(anchor.before.is_empty());
    let new = "n1\nn2\nX\nY\nq1\nq2\nq3\nq4\n";
    assert_eq!(by_text(&anchor, new), Reanchored::Moved(span(3, 2)));
}

#[test]
fn a_short_frame_still_places_the_lines_by_its_offset() {
    // One line of context above (the file's top), three below.
    let old = "l1\nl2\nl3\nl4\nl5\n";
    let anchor = anchor_in(old, 2, 1, Some(blob(1)));
    assert_eq!(anchor.before, ["l1"]);
    assert_eq!(
        by_text(&anchor, "n0\nl1\nl2\nl3\nl4\nl5\n"),
        Reanchored::Moved(span(3, 1))
    );
}

#[test]
fn a_blank_line_can_be_anchored_and_found() {
    let old = "a\n\nb\n";
    let anchor = anchor_in(old, 2, 1, Some(blob(1)));
    assert_eq!(anchor.text, [""]);
    assert_eq!(
        by_text(&anchor, "z\na\n\nb\n"),
        Reanchored::Moved(span(3, 1))
    );
}

#[test]
fn line_endings_do_not_hide_the_lines_from_a_text_search() {
    let new = "l1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9\r\nl10\r\n";
    let anchor = anchor_in(&join(&numbered(10)), 4, 2, Some(blob(1)));
    assert_eq!(by_text(&anchor, new), Reanchored::Moved(span(4, 2)));
}

#[test]
fn a_known_old_text_without_a_map_falls_back_to_the_text_search() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (p, b) = (path("src/a.rs"), blob(2));
    let mut new = numbered(10);
    new.insert(0, "top".to_owned());
    let new = join(&new);
    assert_eq!(
        reanchor(&anchor, Some(&old), present(&p, Some(&b), Some(&new)), None),
        Reanchored::Moved(span(5, 2))
    );
}

#[test]
fn an_anchor_with_no_text_is_never_found() {
    let mut anchor = anchor_in(&join(&numbered(10)), 4, 2, None);
    anchor.text.clear();
    anchor.before.clear();
    anchor.after.clear();
    assert!(matches!(
        by_text(&anchor, &join(&numbered(10))),
        Reanchored::Outdated { .. }
    ));
}

// ---- apply --------------------------------------------------------

#[test]
fn applying_same_keeps_the_content_and_takes_the_new_snapshot_path_and_blob() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (renamed, b) = (path("src/renamed.rs"), blob(1));
    let (applied, status) = apply(
        &anchor,
        &Reanchored::Same,
        &snapshot(2),
        present(&renamed, Some(&b), None),
    );
    assert_eq!(status, AnchorStatus::Current);
    assert_eq!(applied.snapshot_id, snapshot(2));
    assert_eq!(applied.path, renamed);
    assert_eq!(applied.blob, Some(blob(1)));
    assert_eq!(applied.lines, anchor.lines);
    assert_eq!(applied.text, anchor.text);
    assert_eq!(applied.before, anchor.before);
    assert_eq!(applied.after, anchor.after);
    assert_eq!(applied.side, anchor.side);
}

#[test]
fn a_changed_file_whose_anchored_lines_kept_their_numbers_is_current() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    // Only a line below the anchor and its context changed.
    let mut new_lines = numbered(10);
    new_lines[8] = "changed below".to_owned(); // was l9
    let new = join(&new_lines);
    let (p, b) = (path("src/a.rs"), blob(2));
    let new_version = present(&p, Some(&b), Some(&new));
    let outcome = reanchor(
        &anchor,
        Some(&old),
        new_version,
        Some(&exact_map(&old, &new)),
    );
    assert_eq!(outcome, Reanchored::Moved(span(4, 2)));

    let (applied, status) = apply(&anchor, &outcome, &snapshot(2), new_version);
    assert_eq!(status, AnchorStatus::Current);
    assert_eq!(applied.lines, span(4, 2));
    assert_eq!(applied.snapshot_id, snapshot(2));
    assert_eq!(applied.blob, Some(blob(2)));
}

#[test]
fn applying_moved_reads_the_lines_and_their_context_from_the_new_text() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    // Two lines on top, and the line just above the anchored ones rewritten.
    let mut new_lines = vec!["a".to_owned(), "b".to_owned()];
    new_lines.extend(numbered(10));
    new_lines[4] = "changed context".to_owned(); // was l3
    let new = join(&new_lines);
    let (p, b) = (path("src/a.rs"), blob(2));
    let new_version = present(&p, Some(&b), Some(&new));
    let outcome = reanchor(
        &anchor,
        Some(&old),
        new_version,
        Some(&exact_map(&old, &new)),
    );
    assert_eq!(outcome, Reanchored::Moved(span(6, 2)));

    let (applied, status) = apply(&anchor, &outcome, &snapshot(2), new_version);
    assert_eq!(status, AnchorStatus::Moved);
    assert_eq!(applied.lines, span(6, 2));
    assert_eq!(applied.text, anchor.text);
    assert_eq!(applied.before, ["l1", "l2", "changed context"]);
    assert_eq!(applied.after, ["l6", "l7", "l8"]);
    assert_eq!(applied.snapshot_id, snapshot(2));
    assert_eq!(applied.blob, Some(blob(2)));
    assert_eq!(applied.validate(), Ok(()));
}

#[test]
fn applying_outdated_or_file_gone_keeps_the_original_anchor_as_a_quote() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (p, b) = (path("src/a.rs"), blob(2));
    let new = "unrelated\n";
    let version = present(&p, Some(&b), Some(new));

    let (kept, status) = apply(&anchor, &outdated(), &snapshot(2), version);
    assert_eq!((kept, status), (anchor.clone(), AnchorStatus::Outdated));

    let (kept, status) = apply(
        &anchor,
        &Reanchored::FileGone,
        &snapshot(2),
        NewVersion::Gone,
    );
    assert_eq!((kept, status), (anchor.clone(), AnchorStatus::FileGone));
}

#[test]
fn an_outcome_the_new_version_cannot_back_never_changes_the_anchor() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (p, b) = (path("src/a.rs"), blob(2));

    // Moved, but there is no text to read the new lines from.
    let (kept, status) = apply(
        &anchor,
        &Reanchored::Moved(span(6, 2)),
        &snapshot(2),
        present(&p, Some(&b), None),
    );
    assert_eq!((kept, status), (anchor.clone(), AnchorStatus::Outdated));

    // Moved past the end of the text it names.
    let (kept, status) = apply(
        &anchor,
        &Reanchored::Moved(span(40, 2)),
        &snapshot(2),
        present(&p, Some(&b), Some("a\nb\n")),
    );
    assert_eq!((kept, status), (anchor.clone(), AnchorStatus::Outdated));

    // Same or Moved for a file that is gone.
    for outcome in [Reanchored::Same, Reanchored::Moved(span(4, 2))] {
        let (kept, status) = apply(&anchor, &outcome, &snapshot(2), NewVersion::Gone);
        assert_eq!((kept, status), (anchor.clone(), AnchorStatus::FileGone));
    }
}

#[test]
fn a_file_that_comes_back_is_followed_again() {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let (gone, status) = apply(
        &anchor,
        &Reanchored::FileGone,
        &snapshot(2),
        NewVersion::Gone,
    );
    assert_eq!(status, AnchorStatus::FileGone);
    // Round 3: the file is back, shifted down by one.
    let mut new = numbered(10);
    new.insert(0, "top".to_owned());
    let new = join(&new);
    let (p, b) = (path("src/a.rs"), blob(3));
    let version = present(&p, Some(&b), Some(&new));
    let outcome = reanchor(&gone, Some(&old), version, Some(&exact_map(&old, &new)));
    assert_eq!(outcome, Reanchored::Moved(span(5, 2)));
    let (back, status) = apply(&gone, &outcome, &snapshot(3), version);
    assert_eq!(status, AnchorStatus::Moved);
    assert_eq!(back.lines, span(5, 2));
}

/// Round 1 has `l1 ..= l10` and an anchor on `l4 l5`. In round 2 `l4` is
/// edited, so the anchor is outdated and is kept as it was, quoting round 1.
fn outdated_after_round_two() -> (String, Anchor) {
    let old = join(&numbered(10));
    let anchor = anchor_in(&old, 4, 2, Some(blob(1)));
    let mut edited = numbered(10);
    edited[3] = "edited".to_owned();
    let edited = join(&edited);
    let (p, b) = (path("src/a.rs"), blob(2));
    let version = present(&p, Some(&b), Some(&edited));
    let outcome = reanchor(
        &anchor,
        Some(&old),
        version,
        Some(&exact_map(&old, &edited)),
    );
    assert_eq!(outcome, outdated());
    let (kept, status) = apply(&anchor, &outcome, &snapshot(2), version);
    assert_eq!((&kept, status), (&anchor, AnchorStatus::Outdated));
    (old, kept)
}

#[test]
fn an_outdated_anchor_stays_outdated_while_its_lines_are_still_gone() {
    let (old, outdated_anchor) = outdated_after_round_two();
    // Round 3 changes something else; `l4` is still not what it was.
    let mut round_three = numbered(10);
    round_three[3] = "edited again".to_owned();
    round_three.push("tail".to_owned());
    let round_three = join(&round_three);
    let (p, b) = (path("src/a.rs"), blob(3));
    let version = present(&p, Some(&b), Some(&round_three));

    // The quoted version is the old text, so the map is from round 1.
    let by_map = reanchor(
        &outdated_anchor,
        Some(&old),
        version,
        Some(&exact_map(&old, &round_three)),
    );
    let by_text = reanchor(&outdated_anchor, None, version, None);
    assert_eq!(by_map, outdated());
    assert_eq!(by_text, outdated());
    // Stored again, it is the anchor of round 1, untouched.
    let (kept, status) = apply(&outdated_anchor, &by_map, &snapshot(3), version);
    assert_eq!(status, AnchorStatus::Outdated);
    assert_eq!(kept, outdated_anchor);
    assert_eq!(kept.snapshot_id, snapshot(1));
}

#[test]
fn an_outdated_anchor_becomes_file_gone_when_its_file_leaves_the_change_set() {
    let (old, outdated_anchor) = outdated_after_round_two();
    for map in [None, Some(LineMap::identity(10))] {
        let outcome = reanchor(&outdated_anchor, Some(&old), NewVersion::Gone, map.as_ref());
        assert_eq!(outcome, Reanchored::FileGone);
        let (kept, status) = apply(&outdated_anchor, &outcome, &snapshot(3), NewVersion::Gone);
        assert_eq!(status, AnchorStatus::FileGone);
        assert_eq!(kept, outdated_anchor);
    }
}

#[test]
fn an_outdated_anchor_follows_its_lines_when_they_come_back() {
    let (old, outdated_anchor) = outdated_after_round_two();
    // Round 3: `l4` is back as it was, under one new line at the top.
    let mut round_three = numbered(10);
    round_three.insert(0, "top".to_owned());
    let round_three = join(&round_three);
    let (p, b) = (path("src/a.rs"), blob(3));
    let version = present(&p, Some(&b), Some(&round_three));

    let by_map = reanchor(
        &outdated_anchor,
        Some(&old),
        version,
        Some(&exact_map(&old, &round_three)),
    );
    assert_eq!(by_map, Reanchored::Moved(span(5, 2)));
    // Without the old text the quote is searched for in the new one.
    assert_eq!(
        reanchor(&outdated_anchor, None, version, None),
        Reanchored::Moved(span(5, 2))
    );
    let (back, status) = apply(&outdated_anchor, &by_map, &snapshot(3), version);
    assert_eq!(status, AnchorStatus::Moved);
    assert_eq!(back.lines, span(5, 2));
    assert_eq!(back.text, outdated_anchor.text);
    assert_eq!(back.snapshot_id, snapshot(3));
    assert_eq!(back.blob, Some(blob(3)));
    assert_eq!(back.validate(), Ok(()));
}

#[test]
fn an_outdated_anchor_is_current_again_when_its_version_comes_back_exactly() {
    let (old, outdated_anchor) = outdated_after_round_two();
    // Round 3 reverts the edit: the file is round 1's again, blob and all.
    let (p, b) = (path("src/a.rs"), blob(1));
    let version = present(&p, Some(&b), Some(&old));
    let outcome = reanchor(&outdated_anchor, None, version, None);
    assert_eq!(outcome, Reanchored::Same);
    let (back, status) = apply(&outdated_anchor, &outcome, &snapshot(3), version);
    assert_eq!(status, AnchorStatus::Current);
    assert_eq!(back.lines, span(4, 2));
    assert_eq!(back.snapshot_id, snapshot(3));
}

// ---- properties ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Edit {
    Keep,
    Drop,
    InsertAfter,
    InsertBefore,
}

fn edits() -> impl Strategy<Value = Vec<Edit>> {
    prop::collection::vec(
        prop_oneof![
            Just(Edit::Keep),
            Just(Edit::Drop),
            Just(Edit::InsertAfter),
            Just(Edit::InsertBefore),
        ],
        40,
    )
}

/// `lines` with each one kept, dropped or given a new neighbour; the new
/// lines are unique (`tag` and the position).
fn edited(lines: &[String], edits: &[Edit], tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        match edits.get(i).copied().unwrap_or(Edit::Keep) {
            Edit::Keep => out.push(line.clone()),
            Edit::Drop => {}
            Edit::InsertAfter => {
                out.push(line.clone());
                out.push(format!("{tag}-after-{i}"));
            }
            Edit::InsertBefore => {
                out.push(format!("{tag}-before-{i}"));
                out.push(line.clone());
            }
        }
    }
    out
}

/// A text of `len` unique lines, a span of it, and the span's lines.
fn scene(len: usize, start_seed: usize, count_seed: usize) -> (Vec<String>, usize, usize) {
    let old: Vec<String> = (0..len).map(|i| format!("l{i}")).collect();
    let start = start_seed % len;
    let count = 1 + count_seed % (len - start);
    (old, start, count)
}

proptest! {
    /// An edit that touches none of the anchored lines gives `Same` or
    /// `Moved`, with the same text; by the map and without the old text.
    #[test]
    fn an_edit_outside_the_anchored_lines_keeps_the_text(
        len in 1usize..25,
        start_seed in 0usize..100,
        count_seed in 0usize..100,
        above in edits(),
        below in edits(),
        same_blob in any::<bool>(),
    ) {
        let (old, start, count) = scene(len, start_seed, count_seed);
        let anchored = old[start..start + count].to_vec();
        let mut new = edited(&old[..start], &above, "above");
        let moved_to = new.len() + 1;
        new.extend(anchored.clone());
        new.extend(edited(&old[start + count..], &below, "below"));

        let (old_text, new_text) = (join(&old), join(&new));
        let anchor = anchor_in(
            &old_text,
            u32::try_from(start + 1).unwrap(),
            u32::try_from(count).unwrap(),
            Some(blob(1)),
        );
        let unchanged = old == new;
        let new_blob = if same_blob && unchanged { blob(1) } else { blob(2) };
        let p = path("src/a.rs");
        let version = present(&p, Some(&new_blob), Some(&new_text));

        let by_map = reanchor(&anchor, Some(&old_text), version, Some(&exact_map(&old_text, &new_text)));
        let by_text = reanchor(&anchor, None, version, None);
        if new_blob == blob(1) {
            prop_assert_eq!(&by_map, &Reanchored::Same);
            prop_assert_eq!(&by_text, &Reanchored::Same);
        } else {
            let expected = Reanchored::Moved(span(
                u32::try_from(moved_to).unwrap(),
                u32::try_from(count).unwrap(),
            ));
            prop_assert_eq!(&by_map, &expected);
            prop_assert_eq!(&by_text, &expected);
        }

        let (applied, status) = apply(&anchor, &by_map, &snapshot(2), version);
        prop_assert_eq!(&applied.text, &anchored);
        prop_assert_eq!(applied.validate(), Ok(()));
        let new_lines = lines_of(&new_text);
        let at = usize::try_from(applied.lines.start()).unwrap() - 1;
        let expected: Vec<&str> = anchored.iter().map(String::as_str).collect();
        prop_assert_eq!(&new_lines[at..at + count], expected.as_slice());
        prop_assert_eq!(
            status,
            if new_blob == blob(1) || applied.lines == anchor.lines {
                AnchorStatus::Current
            } else {
                AnchorStatus::Moved
            }
        );
    }

    /// An edit inside the anchored lines (one replaced, one deleted, or a line
    /// put between two) gives `Outdated`, whatever happens around it.
    #[test]
    fn an_edit_inside_the_anchored_lines_outdates_the_anchor(
        len in 1usize..25,
        start_seed in 0usize..100,
        count_seed in 0usize..100,
        kind in 0usize..3,
        at_seed in 0usize..100,
        above in edits(),
        below in edits(),
    ) {
        let (old, start, count) = scene(len, start_seed, count_seed);
        let at = at_seed % count;
        let mut inside = old[start..start + count].to_vec();
        match (kind, count) {
            (1, _) => { inside.remove(at); }
            (2, count) if count >= 2 => inside.insert(1 + at_seed % (count - 1), "squeezed".to_owned()),
            _ => inside[at] = "replacement".to_owned(),
        }
        let mut new = edited(&old[..start], &above, "above");
        new.extend(inside);
        new.extend(edited(&old[start + count..], &below, "below"));

        let (old_text, new_text) = (join(&old), join(&new));
        let anchor = anchor_in(
            &old_text,
            u32::try_from(start + 1).unwrap(),
            u32::try_from(count).unwrap(),
            Some(blob(1)),
        );
        let (p, b) = (path("src/a.rs"), blob(2));
        let version = present(&p, Some(&b), Some(&new_text));
        let expected = Reanchored::Outdated { last_seen: anchor.lines };

        let by_map = reanchor(&anchor, Some(&old_text), version, Some(&exact_map(&old_text, &new_text)));
        let by_text = reanchor(&anchor, None, version, None);
        prop_assert_eq!(&by_map, &expected);
        prop_assert_eq!(&by_text, &expected);
        let (kept, status) = apply(&anchor, &by_map, &snapshot(2), version);
        prop_assert_eq!(kept, anchor);
        prop_assert_eq!(status, AnchorStatus::Outdated);
    }

    /// Re-anchoring is idempotent: store the result, look again at the same
    /// new text, and the anchor is where it was stored; storing that changes
    /// nothing.
    #[test]
    fn reanchoring_is_idempotent(
        len in 1usize..25,
        start_seed in 0usize..100,
        count_seed in 0usize..100,
        above in edits(),
        below in edits(),
        blob_known in any::<bool>(),
    ) {
        let (old, start, count) = scene(len, start_seed, count_seed);
        let mut new = edited(&old[..start], &above, "above");
        new.extend(old[start..start + count].to_vec());
        new.extend(edited(&old[start + count..], &below, "below"));
        let (old_text, new_text) = (join(&old), join(&new));
        let anchor = anchor_in(
            &old_text,
            u32::try_from(start + 1).unwrap(),
            u32::try_from(count).unwrap(),
            Some(blob(1)),
        );
        let new_blob = blob(2);
        let p = path("src/a.rs");
        let version = present(&p, blob_known.then_some(&new_blob), Some(&new_text));

        let first = reanchor(&anchor, Some(&old_text), version, Some(&exact_map(&old_text, &new_text)));
        let (stored, status) = apply(&anchor, &first, &snapshot(2), version);
        prop_assert!(matches!(status, AnchorStatus::Moved | AnchorStatus::Current));

        // The stored anchor holds the new text as its old text now.
        let identity = LineMap::identity(super::lines::line_count(&new_text));
        let by_map = reanchor(&stored, Some(&new_text), version, Some(&identity));
        let by_text = reanchor(&stored, None, version, None);
        if blob_known {
            prop_assert_eq!(&by_map, &Reanchored::Same);
            prop_assert_eq!(&by_text, &Reanchored::Same);
        } else {
            // No blob to compare: the lines are found at the same span.
            prop_assert_eq!(&by_map, &Reanchored::Moved(stored.lines));
            prop_assert_eq!(&by_text, &Reanchored::Moved(stored.lines));
        }
        let (again, _) = apply(&stored, &by_map, &snapshot(2), version);
        prop_assert_eq!(again, stored);
    }

    /// `capture` quotes exactly the lines asked for, with the context the file
    /// has, and refuses what is not in the file.
    #[test]
    fn capture_quotes_what_text_lines_counts(
        lines in prop::collection::vec("[a-z ]{0,6}", 0..15),
        final_newline in any::<bool>(),
        crlf in any::<bool>(),
        start in 1u32..20,
        count in 1u32..8,
    ) {
        let eol = if crlf { "\r\n" } else { "\n" };
        let mut text = lines.join(eol);
        if final_newline && !lines.is_empty() {
            text.push_str(eol);
        }
        // `text_lines` is the truth about how many lines there are.
        let seen = lines_of(&text);
        let total = u32::try_from(seen.len()).unwrap();
        let result = capture(snapshot(1), Side::Base, path("f.txt"), span(start, count), None, &text);
        if start + count - 1 > total {
            prop_assert!(matches!(result, Err(GitReviewError::InvalidAnchor(_))));
        } else {
            let anchor = result.unwrap();
            let from = usize::try_from(start).unwrap() - 1;
            let to = from + usize::try_from(count).unwrap();
            prop_assert_eq!(&anchor.text, &seen[from..to].to_vec());
            prop_assert_eq!(anchor.before.len(), from.min(ANCHOR_CONTEXT_LINES));
            prop_assert_eq!(anchor.after.len(), (seen.len() - to).min(ANCHOR_CONTEXT_LINES));
            prop_assert_eq!(&anchor.before[..], &seen[from - anchor.before.len()..from]);
            prop_assert_eq!(&anchor.after[..], &seen[to..to + anchor.after.len()]);
            prop_assert_eq!(anchor.validate(), Ok(()));
        }
    }
}
