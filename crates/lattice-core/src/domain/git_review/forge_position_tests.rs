//! Positions: hand-built diffs for the rules, generated ones for the laws.

use std::collections::BTreeSet;

use proptest::prelude::*;

use super::super::ids::SnapshotId;
use super::super::lines::LineChange;
use super::*;

fn span(start: u32, count: u32) -> LineSpan {
    LineSpan::new(start, count).unwrap()
}

fn lines(first: u32, last: u32) -> LineSpan {
    LineSpan::lines(first, last).unwrap()
}

fn path(value: &str) -> RepoPath {
    RepoPath::parse(value).unwrap()
}

/// `(keep, removed, added)` per change: `keep` unchanged lines, then
/// `removed` old lines became `added` new lines. After the last change come
/// `tail` unchanged lines.
#[derive(Debug, Clone)]
struct Shape {
    changes: Vec<(u32, u32, u32)>,
    tail: u32,
}

struct Built {
    diff: TextDiff,
    map: LineMap,
    old_lines: u32,
    new_lines: u32,
}

fn build(shape: &Shape) -> Built {
    let (mut old, mut new) = (1u32, 1u32);
    let (mut added, mut removed) = (0u32, 0u32);
    let mut changes = Vec::new();
    for &(keep, remove, add) in &shape.changes {
        old += keep;
        new += keep;
        changes.push(LineChange {
            old: span(old, remove),
            new: span(new, add),
            inline: Vec::new(),
        });
        old += remove;
        new += add;
        removed += remove;
        added += add;
    }
    old += shape.tail;
    new += shape.tail;
    let (old_lines, new_lines) = (old - 1, new - 1);
    let diff = TextDiff {
        changes,
        added,
        removed,
        whitespace_only: false,
    };
    let map = diff.line_map(old_lines, new_lines).unwrap();
    Built {
        diff,
        map,
        old_lines,
        new_lines,
    }
}

fn anchor_on(side: Side, lines: LineSpan) -> Anchor {
    Anchor {
        snapshot_id: SnapshotId::parse("snap-1").unwrap(),
        side,
        path: path("src/a.rs"),
        lines,
        blob: None,
        text: Vec::new(),
        before: Vec::new(),
        after: Vec::new(),
    }
}

fn position_at(built: &Built, side: Side, lines: LineSpan) -> DomainResult<DiffPosition> {
    position_for_anchor(
        &anchor_on(side, lines),
        AnchorStatus::Current,
        &path("src/a.rs"),
        None,
        &built.diff,
        &built.map,
    )
}

/// 20 lines each side; old line 10 became new line 10.
fn one_line_replaced() -> Built {
    build(&Shape {
        changes: vec![(9, 1, 1)],
        tail: 10,
    })
}

/// Old lines 1–20; two new lines inserted before old line 5, so new line 7 is
/// old line 5 and the file has 22 lines.
fn two_lines_inserted() -> Built {
    build(&Shape {
        changes: vec![(4, 0, 2)],
        tail: 16,
    })
}

#[test]
fn only_hunks_and_three_lines_around_them_are_commentable() {
    let built = one_line_replaced();
    for side in [Side::Base, Side::Head] {
        assert!(commentable(&built.diff, side, span(10, 1), 3));
        assert!(
            commentable(&built.diff, side, lines(7, 13), 3),
            "3 above and 3 below"
        );
        assert!(!commentable(&built.diff, side, span(6, 1), 3));
        assert!(!commentable(&built.diff, side, span(14, 1), 3));
        assert!(
            !commentable(&built.diff, side, lines(6, 10), 3),
            "starts outside"
        );
        assert!(
            !commentable(&built.diff, side, lines(10, 14), 3),
            "ends outside"
        );
        assert!(
            !commentable(&built.diff, side, span(10, 0), 3),
            "no line is no comment"
        );
    }
}

#[test]
fn context_is_a_parameter() {
    let built = one_line_replaced();
    assert!(!commentable(&built.diff, Side::Head, span(8, 1), 1));
    assert!(commentable(&built.diff, Side::Head, span(9, 1), 1));
    assert!(commentable(&built.diff, Side::Head, span(8, 1), 2));
    assert!(commentable(&built.diff, Side::Head, span(10, 1), 0));
    assert!(!commentable(&built.diff, Side::Head, span(11, 1), 0));
}

#[test]
fn a_pure_insertion_shows_the_lines_around_the_place_it_sits() {
    let built = two_lines_inserted();
    // On the head side the inserted lines 5–6 and 3 lines of context.
    assert!(commentable(&built.diff, Side::Head, lines(2, 9), 3));
    assert!(!commentable(&built.diff, Side::Head, span(1, 1), 3));
    assert!(!commentable(&built.diff, Side::Head, span(10, 1), 3));
    // On the base side it is empty, so only the context around it: old
    // lines 2–7.
    assert!(commentable(&built.diff, Side::Base, lines(2, 7), 3));
    assert!(!commentable(&built.diff, Side::Base, span(1, 1), 3));
    assert!(!commentable(&built.diff, Side::Base, span(8, 1), 3));
}

#[test]
fn hunks_whose_context_touches_are_one_and_a_gap_of_hidden_lines_is_not() {
    // Changes at lines 5 and 12: context 2–8 and 9–15 touch, so one hunk.
    let touching = build(&Shape {
        changes: vec![(4, 1, 1), (6, 1, 1)],
        tail: 10,
    });
    assert!(commentable(&touching.diff, Side::Head, lines(2, 15), 3));
    // Changes at lines 5 and 13: context 2–8 and 10–16 leave line 9 hidden.
    let apart = build(&Shape {
        changes: vec![(4, 1, 1), (7, 1, 1)],
        tail: 10,
    });
    assert!(commentable(&apart.diff, Side::Head, lines(2, 8), 3));
    assert!(commentable(&apart.diff, Side::Head, lines(10, 16), 3));
    assert!(!commentable(&apart.diff, Side::Head, span(9, 1), 3));
    assert!(
        !commentable(&apart.diff, Side::Head, lines(8, 10), 3),
        "crosses a hidden line"
    );
}

#[test]
fn an_added_line_carries_only_its_new_number() {
    let built = two_lines_inserted();
    let position = position_at(&built, Side::Head, span(5, 1)).unwrap();
    assert_eq!(position.path, path("src/a.rs"));
    assert_eq!(position.old_path, None);
    let point = LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(5),
    };
    assert_eq!(
        position.target,
        PositionTarget::Lines {
            start: point,
            end: point
        }
    );
}

#[test]
fn a_removed_line_carries_only_its_old_number() {
    // Old line 10 removed; new has 19 lines.
    let built = build(&Shape {
        changes: vec![(9, 1, 0)],
        tail: 10,
    });
    let position = position_at(&built, Side::Base, span(10, 1)).unwrap();
    let point = LinePoint {
        side: Side::Base,
        old_line: Some(10),
        new_line: None,
    };
    assert_eq!(
        position.target,
        PositionTarget::Lines {
            start: point,
            end: point
        }
    );
}

#[test]
fn an_unchanged_line_carries_both_numbers_from_the_line_map() {
    let built = two_lines_inserted();
    // New line 8 is old line 6; new line 3 is old line 3.
    for (new, old) in [(8, 6), (3, 3), (7, 5)] {
        let position = position_at(&built, Side::Head, span(new, 1)).unwrap();
        let point = LinePoint {
            side: Side::Head,
            old_line: Some(old),
            new_line: Some(new),
        };
        assert_eq!(
            position.target,
            PositionTarget::Lines {
                start: point,
                end: point
            },
            "new line {new}"
        );
        assert!(point.is_context());
    }
    // The same line anchored on the base side keeps the base side and both
    // numbers.
    let position = position_at(&built, Side::Base, span(6, 1)).unwrap();
    assert_eq!(
        position.target,
        PositionTarget::Lines {
            start: LinePoint {
                side: Side::Base,
                old_line: Some(6),
                new_line: Some(8)
            },
            end: LinePoint {
                side: Side::Base,
                old_line: Some(6),
                new_line: Some(8)
            },
        }
    );
}

#[test]
fn a_range_has_a_point_at_each_end() {
    let built = two_lines_inserted();
    // New lines 4–7: unchanged 4, added 5 and 6, unchanged 7 (old 5).
    let position = position_at(&built, Side::Head, lines(4, 7)).unwrap();
    assert_eq!(
        position.target,
        PositionTarget::Lines {
            start: LinePoint {
                side: Side::Head,
                old_line: Some(4),
                new_line: Some(4)
            },
            end: LinePoint {
                side: Side::Head,
                old_line: Some(5),
                new_line: Some(7)
            },
        }
    );
}

#[test]
fn a_renamed_file_keeps_its_old_path() {
    let built = one_line_replaced();
    let old = path("src/old.rs");
    let position = position_for_anchor(
        &anchor_on(Side::Head, span(10, 1)),
        AnchorStatus::Moved,
        &path("src/a.rs"),
        Some(&old),
        &built.diff,
        &built.map,
    )
    .unwrap();
    assert_eq!(position.path, path("src/a.rs"));
    assert_eq!(position.old_path, Some(old));
}

#[test]
fn a_base_anchor_on_a_renamed_file_is_placed_at_the_heads_path() {
    // The anchor quotes the old version, so it holds the old name; the forge
    // wants the file's path in the head, which the caller knows from the
    // snapshot's change.
    let built = one_line_replaced();
    let (old, new) = (path("src/a.rs"), path("src/b.rs"));
    let mut anchor = anchor_on(Side::Base, span(10, 1));
    anchor.path = old.clone();
    let position = position_for_anchor(
        &anchor,
        AnchorStatus::Current,
        &new,
        Some(&old),
        &built.diff,
        &built.map,
    )
    .unwrap();
    assert_eq!(position.path, new, "the head's path, not the anchor's");
    assert_eq!(position.old_path, Some(old));
    assert!(matches!(
        position.target,
        PositionTarget::Lines { start, .. } if start.side == Side::Base
    ));
}

#[test]
fn an_outdated_anchor_is_refused_with_the_way_out() {
    let built = one_line_replaced();
    let refused = position_for_anchor(
        &anchor_on(Side::Head, span(10, 1)),
        AnchorStatus::Outdated,
        &path("src/a.rs"),
        None,
        &built.diff,
        &built.map,
    );
    assert_eq!(
        refused,
        Err(GitReviewError::Refused(
            "Re-anchor or post as a file comment".into()
        ))
    );
}

#[test]
fn an_anchor_whose_file_left_the_change_request_is_refused() {
    let built = one_line_replaced();
    let refused = position_for_anchor(
        &anchor_on(Side::Head, span(10, 1)),
        AnchorStatus::FileGone,
        &path("src/a.rs"),
        None,
        &built.diff,
        &built.map,
    );
    assert!(
        matches!(refused, Err(GitReviewError::Refused(reason)) if reason.contains("no longer part"))
    );
}

#[test]
fn lines_outside_every_hunk_are_refused_with_the_way_out() {
    let built = one_line_replaced();
    let refused = position_at(&built, Side::Head, span(2, 1));
    assert_eq!(
        refused,
        Err(GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.into()))
    );
    // A span that starts in a hunk and ends outside is refused too.
    assert!(position_at(&built, Side::Head, lines(12, 16)).is_err());
}

#[test]
fn an_empty_anchor_is_invalid_rather_than_refused() {
    let built = one_line_replaced();
    assert!(matches!(
        position_at(&built, Side::Head, span(10, 0)),
        Err(GitReviewError::InvalidAnchor(_))
    ));
}

#[test]
fn a_file_with_no_hunk_takes_only_a_file_comment() {
    // A mode change: the diff has no changes.
    let built = build(&Shape {
        changes: vec![],
        tail: 12,
    });
    assert!(position_at(&built, Side::Head, span(3, 1)).is_err());
    let position = DiffPosition::file(path("src/a.rs"), None);
    assert_eq!(position.target, PositionTarget::File);
    assert_eq!(position.head_lines(), None);
}

#[test]
fn head_lines_are_the_new_lines_a_suggestion_would_replace() {
    let built = two_lines_inserted();
    let added = position_at(&built, Side::Head, lines(5, 6)).unwrap();
    assert_eq!(added.head_lines(), Some(lines(5, 6)));
    let context = position_at(&built, Side::Base, lines(3, 4)).unwrap();
    assert_eq!(context.head_lines(), Some(lines(3, 4)));

    let removal = build(&Shape {
        changes: vec![(9, 2, 0)],
        tail: 10,
    });
    let removed = position_at(&removal, Side::Base, lines(10, 11)).unwrap();
    assert_eq!(
        removed.head_lines(),
        None,
        "removed lines have no new version"
    );
}

#[test]
fn a_base_range_over_removed_or_added_lines_has_no_head_lines() {
    // Old lines 10 and 11 are gone: old 9 and old 12 sit side by side in the
    // new version, which does not hold what the range covers between them.
    let removal = build(&Shape {
        changes: vec![(9, 2, 0)],
        tail: 10,
    });
    let over_removed = position_at(&removal, Side::Base, lines(9, 12)).unwrap();
    assert_eq!(over_removed.head_lines(), None);
    // Two lines were added between old 4 and old 5: new 3..8 is not old 3..6.
    let insertion = two_lines_inserted();
    let over_added = position_at(&insertion, Side::Base, lines(3, 6)).unwrap();
    assert_eq!(over_added.head_lines(), None);
    // Unchanged lines on both sides of a change that is not between them.
    let beside = position_at(&insertion, Side::Base, lines(5, 6)).unwrap();
    assert_eq!(beside.head_lines(), Some(lines(7, 8)));
    // A line replaced by another is not what the range covers either, though
    // the ends are as far apart on both sides.
    let replaced = one_line_replaced();
    let over_replaced = position_at(&replaced, Side::Base, lines(9, 11)).unwrap();
    assert_eq!(over_replaced.head_lines(), None);
}

#[test]
fn an_imported_position_gives_its_side_and_lines() {
    let built = two_lines_inserted();
    let from = |start: LinePoint, end: LinePoint| DiffPosition {
        path: path("src/a.rs"),
        old_path: None,
        target: PositionTarget::Lines { start, end },
    };
    let head_only = |line| LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    };
    let base_only = |line| LinePoint {
        side: Side::Base,
        old_line: Some(line),
        new_line: None,
    };
    // A forge that names only the new line of a changed line.
    assert_eq!(
        anchor_lines_from_position(&from(head_only(5), head_only(6)), &built.diff, &built.map),
        Some((Side::Head, lines(5, 6)))
    );
    // And only the old number of a line on the base side.
    assert_eq!(
        anchor_lines_from_position(&from(base_only(4), base_only(5)), &built.diff, &built.map),
        Some((Side::Base, lines(4, 5)))
    );
    // A context line named by both numbers.
    let both = LinePoint {
        side: Side::Head,
        old_line: Some(6),
        new_line: Some(8),
    };
    assert_eq!(
        anchor_lines_from_position(&from(both, both), &built.diff, &built.map),
        Some((Side::Head, span(8, 1)))
    );
}

#[test]
fn an_imported_position_that_does_not_fit_the_diff_gives_nothing() {
    let built = two_lines_inserted();
    let lines_between = |start: LinePoint, end: LinePoint| DiffPosition {
        path: path("src/a.rs"),
        old_path: None,
        target: PositionTarget::Lines { start, end },
    };
    let head = |line| LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: Some(line),
    };
    let base = |line| LinePoint {
        side: Side::Base,
        old_line: Some(line),
        new_line: None,
    };
    let check =
        |position: DiffPosition| anchor_lines_from_position(&position, &built.diff, &built.map);
    // A file comment names no lines.
    assert_eq!(check(DiffPosition::file(path("src/a.rs"), None)), None);
    // Ends on different sides.
    assert_eq!(check(lines_between(base(4), head(6))), None);
    // Runs backwards.
    assert_eq!(check(lines_between(head(6), head(5))), None);
    // Line zero, and a point with no line at all.
    assert_eq!(check(lines_between(head(0), head(1))), None);
    let nothing = LinePoint {
        side: Side::Head,
        old_line: None,
        new_line: None,
    };
    assert_eq!(check(lines_between(nothing, nothing)), None);
    // The side's own number is missing.
    let wrong_side = LinePoint {
        side: Side::Head,
        old_line: Some(5),
        new_line: None,
    };
    assert_eq!(check(lines_between(wrong_side, wrong_side)), None);
    // Both numbers, but not the same line: new 8 is old 6, not old 7.
    let mismatched = LinePoint {
        side: Side::Head,
        old_line: Some(7),
        new_line: Some(8),
    };
    assert_eq!(check(lines_between(mismatched, mismatched)), None);
    // Outside every hunk.
    assert_eq!(check(lines_between(head(20), head(20))), None);
}

fn arb_shape() -> impl Strategy<Value = Shape> {
    (
        prop::collection::vec((0u32..9, 0u32..5, 0u32..5), 0..6),
        0u32..9,
    )
        .prop_map(|(raw, tail)| {
            let changes = raw
                .into_iter()
                .enumerate()
                .map(|(index, (keep, removed, added))| {
                    // Changes with nothing between them would be one change.
                    let keep = if index == 0 { keep } else { keep.max(1) };
                    let added = if removed == 0 && added == 0 { 1 } else { added };
                    (keep, removed, added)
                })
                .collect();
            Shape { changes, tail }
        })
}

fn lines_of(built: &Built, side: Side) -> u32 {
    match side {
        Side::Base => built.old_lines,
        Side::Head => built.new_lines,
    }
}

/// The lines a forge shows on `side`, from first principles: every line within
/// three of a change's span on that side.
fn visible_lines(built: &Built, side: Side) -> BTreeSet<u32> {
    let mut visible = BTreeSet::new();
    for change in &built.diff.changes {
        let span = match side {
            Side::Base => change.old,
            Side::Head => change.new,
        };
        let from = span.start().saturating_sub(3).max(1);
        let to = span.end_exclusive() + 3;
        visible.extend(from..to);
    }
    visible
}

proptest! {
    #[test]
    fn commentable_means_every_line_is_within_three_of_a_change(
        shape in arb_shape(),
        start in 1u32..40,
        count in 1u32..8,
        head in any::<bool>(),
    ) {
        let built = build(&shape);
        let side = if head { Side::Head } else { Side::Base };
        let candidate = span(start, count);
        let visible = visible_lines(&built, side);
        let expected = candidate.iter().all(|line| visible.contains(&line));
        prop_assert_eq!(commentable(&built.diff, side, candidate, 3), expected);
    }

    #[test]
    fn a_position_names_the_lines_it_came_from_and_back_again(
        shape in arb_shape(),
        start in 1u32..40,
        count in 1u32..6,
        head in any::<bool>(),
    ) {
        let built = build(&shape);
        let side = if head { Side::Head } else { Side::Base };
        prop_assume!(start + count - 1 <= lines_of(&built, side));
        let wanted = span(start, count);
        let commentable_here = commentable(&built.diff, side, wanted, 3);
        match position_at(&built, side, wanted) {
            Err(refused) => {
                prop_assert!(!commentable_here);
                prop_assert_eq!(refused, GitReviewError::Refused(REANCHOR_OR_FILE_COMMENT.into()));
            }
            Ok(first) => {
                prop_assert!(commentable_here);
                let (back_side, back_lines) =
                    anchor_lines_from_position(&first, &built.diff, &built.map)
                        .expect("a position made from an anchor places again");
                prop_assert_eq!((back_side, back_lines), (side, wanted));
                // Position to lines to position is the identity.
                let again = position_at(&built, back_side, back_lines).unwrap();
                prop_assert_eq!(again, first);
            }
        }
    }

    #[test]
    fn a_points_numbers_follow_what_the_line_is(
        shape in arb_shape(),
        line in 1u32..40,
        head in any::<bool>(),
    ) {
        let built = build(&shape);
        let side = if head { Side::Head } else { Side::Base };
        prop_assume!(line <= lines_of(&built, side));
        prop_assume!(commentable(&built.diff, side, span(line, 1), 3));
        let found = position_at(&built, side, span(line, 1)).unwrap();
        let PositionTarget::Lines { start, end } = found.target else {
            panic!("a line comment has lines");
        };
        prop_assert_eq!(start, end);
        prop_assert_eq!(start.side, side);
        match side {
            Side::Head => {
                prop_assert_eq!(start.new_line, Some(line));
                prop_assert_eq!(start.old_line, built.map.old_line(line));
            }
            Side::Base => {
                prop_assert_eq!(start.old_line, Some(line));
                prop_assert_eq!(start.new_line, built.map.new_line(line));
            }
        }
        // Both numbers or exactly one, never none.
        prop_assert!(start.old_line.is_some() || start.new_line.is_some());
    }

    #[test]
    fn every_changed_line_is_commentable_on_its_own_side(shape in arb_shape()) {
        let built = build(&shape);
        for change in &built.diff.changes {
            for line in change.new.iter() {
                prop_assert!(commentable(&built.diff, Side::Head, span(line, 1), 3));
            }
            for line in change.old.iter() {
                prop_assert!(commentable(&built.diff, Side::Base, span(line, 1), 3));
            }
        }
    }

    #[test]
    fn a_commentable_span_stays_commentable_when_shortened(
        shape in arb_shape(),
        start in 1u32..40,
        count in 2u32..8,
        head in any::<bool>(),
    ) {
        let built = build(&shape);
        let side = if head { Side::Head } else { Side::Base };
        let whole = span(start, count);
        prop_assume!(commentable(&built.diff, side, whole, 3));
        prop_assert!(commentable(&built.diff, side, span(start, count - 1), 3));
        prop_assert!(commentable(&built.diff, side, span(start + 1, count - 1), 3));
    }
}
