use super::*;
use lattice_core::domain::git_review::LineRun;
use proptest::prelude::*;

fn spans(diff: &TextDiff) -> Vec<(u32, u32, u32, u32)> {
    diff.changes
        .iter()
        .map(|change| {
            (
                change.old.start(),
                change.old.count(),
                change.new.start(),
                change.new.count(),
            )
        })
        .collect()
}

fn exact() -> DiffOptions {
    DiffOptions::EXACT
}

#[test]
fn identical_texts_have_no_changes_and_an_identity_map() {
    let diff = ImaraDiff.diff("a\nb\n", "a\nb\n", &DiffOptions::default());
    assert!(diff.changes.is_empty());
    assert_eq!(
        (diff.added, diff.removed, diff.whitespace_only),
        (0, 0, false)
    );
    assert_eq!(ImaraDiff.line_map("a\nb\n", "a\nb\n"), LineMap::identity(2));
    assert_eq!(ImaraDiff.line_map("", ""), LineMap::identity(0));
}

#[test]
fn a_modified_line_is_one_block_with_both_sides() {
    let diff = ImaraDiff.diff("a\nb\nc\n", "a\nB\nc\n", &DiffOptions::default());
    assert_eq!(spans(&diff), vec![(2, 1, 2, 1)]);
    assert_eq!((diff.added, diff.removed), (1, 1));
}

#[test]
fn an_insertion_sits_before_the_line_it_precedes() {
    let diff = ImaraDiff.diff("a\nc\n", "a\nb\nc\n", &DiffOptions::default());
    assert_eq!(spans(&diff), vec![(2, 0, 2, 1)]);
    assert_eq!((diff.added, diff.removed), (1, 0));
}

#[test]
fn an_insertion_at_the_end_sits_one_past_the_last_line() {
    let diff = ImaraDiff.diff("a\n", "a\nb\n", &DiffOptions::default());
    assert_eq!(spans(&diff), vec![(2, 0, 2, 1)]);
}

#[test]
fn a_deletion_has_an_empty_new_side() {
    let diff = ImaraDiff.diff("a\nb\nc\n", "a\nc\n", &DiffOptions::default());
    assert_eq!(spans(&diff), vec![(2, 1, 2, 0)]);
    assert_eq!((diff.added, diff.removed), (0, 1));
}

#[test]
fn a_new_file_is_all_added_and_a_removed_file_all_removed() {
    let added = ImaraDiff.diff("", "a\nb\n", &DiffOptions::default());
    assert_eq!(spans(&added), vec![(1, 0, 1, 2)]);
    assert_eq!((added.added, added.removed), (2, 0));
    let removed = ImaraDiff.diff("a\nb\n", "", &DiffOptions::default());
    assert_eq!(spans(&removed), vec![(1, 2, 1, 0)]);
    assert_eq!((removed.added, removed.removed), (0, 2));
}

#[test]
fn line_endings_count_only_when_asked() {
    let (crlf, lf) = ("a\r\nb\r\n", "a\nb\n");
    assert!(ImaraDiff
        .diff(crlf, lf, &DiffOptions::default())
        .changes
        .is_empty());
    let exact_eol = DiffOptions {
        whitespace: Whitespace::Exact,
        eol: Eol::Exact,
    };
    let diff = ImaraDiff.diff(crlf, lf, &exact_eol);
    assert_eq!(spans(&diff), vec![(1, 2, 1, 2)]);
    // Ignoring whitespace but not endings still sees the endings.
    let eol_only = DiffOptions {
        whitespace: Whitespace::IgnoreAll,
        eol: Eol::Exact,
    };
    assert_eq!(
        spans(&ImaraDiff.diff(crlf, lf, &eol_only)),
        vec![(1, 2, 1, 2)]
    );
}

#[test]
fn a_missing_final_newline_is_a_change_only_when_endings_are_exact() {
    assert!(ImaraDiff
        .diff("a\nb", "a\nb\n", &DiffOptions::default())
        .changes
        .is_empty());
    assert_eq!(
        spans(&ImaraDiff.diff("a\nb", "a\nb\n", &exact())),
        vec![(2, 1, 2, 1)]
    );
}

#[test]
fn whitespace_modes_compare_normalized_lines_and_report_original_numbers() {
    let (old, new) = ("a  \nb c\nd\n", "a\nbc\ne\n");
    let trailing = DiffOptions {
        whitespace: Whitespace::IgnoreTrailing,
        eol: Eol::Normalize,
    };
    // "a  " equals "a" at the end of the line; "b c" is not "bc"; "d" is not "e".
    assert_eq!(
        spans(&ImaraDiff.diff(old, new, &trailing)),
        vec![(2, 2, 2, 2)]
    );
    let all = DiffOptions {
        whitespace: Whitespace::IgnoreAll,
        eol: Eol::Normalize,
    };
    assert_eq!(spans(&ImaraDiff.diff(old, new, &all)), vec![(3, 1, 3, 1)]);
    assert_eq!(
        spans(&ImaraDiff.diff(old, new, &exact())),
        vec![(1, 3, 1, 3)]
    );
}

#[test]
fn whitespace_only_means_nothing_changes_once_whitespace_is_ignored() {
    let default = DiffOptions::default();
    assert!(
        ImaraDiff
            .diff("x = 1\n", "x  =  1\n", &default)
            .whitespace_only
    );
    assert!(
        ImaraDiff
            .diff("x = 1\r\n", "x = 1\n", &exact())
            .whitespace_only
    );
    assert!(
        !ImaraDiff
            .diff("x = 1\n", "x = 2\n", &default)
            .whitespace_only
    );
    assert!(!ImaraDiff.diff("a\n", "a\n", &default).whitespace_only);
    // A change that mixes a real edit with whitespace is not whitespace-only.
    assert!(
        !ImaraDiff
            .diff("x = 1\ny\n", "x  = 1\nz\n", &default)
            .whitespace_only
    );
    let all = DiffOptions {
        whitespace: Whitespace::IgnoreAll,
        eol: Eol::Normalize,
    };
    assert!(!ImaraDiff.diff("x = 1\n", "x = 2\n", &all).whitespace_only);
}

#[test]
fn inline_edits_are_utf16_columns_with_wide_and_astral_characters() {
    // `🎉` is two UTF-16 units; `漢字` and `日本` are one unit per character.
    let diff = ImaraDiff.diff(
        "let 🎉 = 漢字;\n",
        "let 🎉 = 日本;\n",
        &DiffOptions::default(),
    );
    assert_eq!(
        diff.changes[0].inline,
        vec![InlineEdit {
            old_line: 1,
            old_from: 9,
            old_to: 11,
            new_line: 1,
            new_from: 9,
            new_to: 11,
        }]
    );
    let diff = ImaraDiff.diff("a 🎉 b\n", "a 🚀 b\n", &DiffOptions::default());
    assert_eq!(
        diff.changes[0].inline,
        vec![InlineEdit {
            old_line: 1,
            old_from: 2,
            old_to: 4,
            new_line: 1,
            new_from: 2,
            new_to: 4,
        }]
    );
}

#[test]
fn an_inserted_token_is_an_empty_range_on_the_old_side() {
    let diff = ImaraDiff.diff("foo(a)\n", "foo(a, b)\n", &DiffOptions::default());
    assert_eq!(
        diff.changes[0].inline,
        vec![InlineEdit {
            old_line: 1,
            old_from: 5,
            old_to: 5,
            new_line: 1,
            new_from: 5,
            new_to: 8,
        }]
    );
}

#[test]
fn inline_edits_follow_their_line_numbers_inside_a_block() {
    let diff = ImaraDiff.diff(
        "keep\none 1\ntwo 2\nkeep\n",
        "keep\none 9\ntwo 8\nkeep\n",
        &DiffOptions::default(),
    );
    assert_eq!(spans(&diff), vec![(2, 2, 2, 2)]);
    let lines: Vec<(u32, u32)> = diff.changes[0]
        .inline
        .iter()
        .map(|edit| (edit.old_line, edit.new_line))
        .collect();
    assert_eq!(lines, vec![(2, 2), (3, 3)]);
}

#[test]
fn blocks_with_unequal_sides_get_no_inline_edits() {
    let diff = ImaraDiff.diff("a b\n", "a b\nc d\n", &DiffOptions::default());
    assert!(diff.changes.iter().all(|change| change.inline.is_empty()));
}

fn numbered(count: usize, suffix: &str) -> String {
    (0..count)
        .map(|index| format!("line {index} {suffix}\n"))
        .collect()
}

#[test]
fn inline_edits_stop_at_fifty_lines_per_block() {
    let within = ImaraDiff.diff(
        &numbered(50, "old"),
        &numbered(50, "new"),
        &DiffOptions::default(),
    );
    assert_eq!(within.changes.len(), 1);
    assert_eq!(within.changes[0].inline.len(), 50);
    let past = ImaraDiff.diff(
        &numbered(51, "old"),
        &numbered(51, "new"),
        &DiffOptions::default(),
    );
    assert_eq!(spans(&past), vec![(1, 51, 1, 51)]);
    assert!(past.changes[0].inline.is_empty());
}

#[test]
fn very_long_lines_get_no_inline_edits() {
    let long = "x".repeat(INLINE_LINE_BYTES + 1);
    let diff = ImaraDiff.diff(
        &format!("{long} a\n"),
        &format!("{long} b\n"),
        &DiffOptions::default(),
    );
    assert_eq!(spans(&diff), vec![(1, 1, 1, 1)]);
    assert!(diff.changes[0].inline.is_empty());
}

#[test]
fn the_line_map_is_the_gaps_of_the_exact_diff() {
    // old: a b c d e    new: a X c d Y Z e
    let map = ImaraDiff.line_map("a\nb\nc\nd\ne\n", "a\nX\nc\nd\nY\nZ\ne\n");
    assert_eq!(
        map.runs(),
        &[
            LineRun {
                old_start: 1,
                new_start: 1,
                len: 1
            },
            LineRun {
                old_start: 3,
                new_start: 3,
                len: 2
            },
            LineRun {
                old_start: 5,
                new_start: 7,
                len: 1
            },
        ]
    );
    assert_eq!(map.new_line(2), None);
    assert_eq!(map.old_line(7), Some(5));
}

#[test]
fn the_line_map_sees_whitespace_but_not_how_a_line_ends() {
    // A line whose trailing space changed did not survive.
    let map = ImaraDiff.line_map("a \nb\n", "a\nb\n");
    assert_eq!(map.new_line(1), None);
    assert_eq!(map.new_line(2), Some(2));
    // Indentation is part of a line.
    let map = ImaraDiff.line_map("a\n  b\n", "a\nb\n");
    assert_eq!(map.new_line(1), Some(1));
    assert_eq!(map.new_line(2), None);
}

/// A file that gains its final newline, or goes from CRLF to LF, has the same
/// lines: every one of them maps (forge positions are byte-exact; they use the
/// exact diff, not this).
#[test]
fn the_line_map_keeps_every_line_when_only_the_endings_change() {
    let map = ImaraDiff.line_map("a\nb", "a\nb\n");
    assert_eq!(map, LineMap::identity(2));
    let map = ImaraDiff.line_map("a\r\nb\r\n", "a\nb\n");
    assert_eq!(map, LineMap::identity(2));
    let map = ImaraDiff.line_map("a\nb\n", "a\r\nb\r\n");
    assert_eq!(map, LineMap::identity(2));
    // Mixed endings, and a changed line among them.
    let map = ImaraDiff.line_map("a\r\nb\nc", "a\nX\r\nc\n");
    assert_eq!(map.new_line(1), Some(1));
    assert_eq!(map.new_line(2), None);
    assert_eq!(map.new_line(3), Some(3));
}

#[test]
fn tokens_concatenate_back_to_their_line() {
    for line in [
        "",
        "foo(a, b)",
        "  indent\t\tx",
        "a_b-c.d",
        "🎉🎉 x",
        "漢字 日本",
    ] {
        assert_eq!(tokens(line).concat(), line);
    }
    assert_eq!(tokens("a_b-c"), vec!["a_b", "-", "c"]);
    assert_eq!(tokens("((x))"), vec!["(", "(", "x", ")", ")"]);
    assert_eq!(tokens("a  b"), vec!["a", "  ", "b"]);
}

fn replay(old: &[&str], new: &[&str], changes: &[LineChange]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut next_old = 1u32;
    for change in changes {
        for line in next_old..change.old.start() {
            out.push(old[(line - 1) as usize].to_string());
        }
        for line in change.new.iter() {
            out.push(new[(line - 1) as usize].to_string());
        }
        next_old = change.old.end_exclusive();
    }
    for line in next_old..=old.len() as u32 {
        out.push(old[(line - 1) as usize].to_string());
    }
    out
}

proptest! {
    #[test]
    fn applying_the_changes_to_the_old_lines_gives_the_new_lines(
        old in "[ab \\r\\n]{0,40}",
        new in "[ab \\r\\n]{0,40}",
    ) {
        let diff = ImaraDiff.diff(&old, &new, &exact());
        let old_lines: Vec<&str> = text_lines(&old).collect();
        let new_lines: Vec<&str> = text_lines(&new).collect();
        let replayed = replay(&old_lines, &new_lines, &diff.changes);
        let expected: Vec<String> = new_lines.iter().map(|line| line.to_string()).collect();
        prop_assert_eq!(replayed, expected);
        let added: u32 = diff.changes.iter().map(|change| change.new.count()).sum();
        let removed: u32 = diff.changes.iter().map(|change| change.old.count()).sum();
        prop_assert_eq!((diff.added, diff.removed), (added, removed));
        // The blocks are in order and the gaps between them agree on both sides.
        prop_assert!(diff.line_map(line_count(&old), line_count(&new)).is_ok());
    }

    #[test]
    fn the_line_map_maps_only_equal_lines_and_in_order(
        old in "[ab \\r\\n]{0,40}",
        new in "[ab \\r\\n]{0,40}",
    ) {
        let map = ImaraDiff.line_map(&old, &new);
        let old_lines: Vec<&str> = text_lines(&old).collect();
        let new_lines: Vec<&str> = text_lines(&new).collect();
        let mut previous = 0u32;
        for line in 1..=old_lines.len() as u32 {
            if let Some(target) = map.new_line(line) {
                prop_assert!(target > previous, "the map must be increasing");
                previous = target;
                prop_assert_eq!(old_lines[(line - 1) as usize], new_lines[(target - 1) as usize]);
                prop_assert_eq!(map.old_line(target), Some(line));
            }
        }
    }

    #[test]
    fn converting_every_line_ending_keeps_every_line_in_the_map(text in "[ab \\n]{0,40}") {
        let converted = text.replace('\n', "\r\n");
        let map = ImaraDiff.line_map(&text, &converted);
        prop_assert_eq!(map, LineMap::identity(line_count(&text)));
    }

    #[test]
    fn every_line_has_one_ending_that_agrees_with_text_lines(text in "[ab \\r\\n]{0,40}") {
        let lines = Lines::of(&text, Eol::Exact);
        prop_assert_eq!(lines.content.len(), lines.endings.len());
        prop_assert_eq!(lines.content.len() as u32, line_count(&text));
    }

    #[test]
    fn a_default_diff_has_ordered_blocks_whose_gaps_agree(
        old in "[ab \\t\\r\\n]{0,40}",
        new in "[ab \\t\\r\\n]{0,40}",
    ) {
        let diff = ImaraDiff.diff(&old, &new, &DiffOptions::default());
        let (mut old_next, mut new_next) = (1u32, 1u32);
        for change in &diff.changes {
            prop_assert!(change.old.start() >= old_next && change.new.start() >= new_next);
            prop_assert_eq!(change.old.start() - old_next, change.new.start() - new_next);
            old_next = change.old.end_exclusive();
            new_next = change.new.end_exclusive();
        }
        prop_assert_eq!(
            (line_count(&old) + 1).saturating_sub(old_next),
            (line_count(&new) + 1).saturating_sub(new_next)
        );
    }
}

#[test]
fn the_diff_of_two_empty_texts_is_empty() {
    assert_eq!(
        ImaraDiff.diff("", "", &DiffOptions::default()),
        TextDiff::default()
    );
}

#[test]
fn the_indent_heuristic_reads_lines_as_they_were_written_when_whitespace_is_ignored() {
    let old = Lines::of("fn a() {\n    x\n}\n", Eol::Normalize);
    let new = Lines::of("fn a() {\n        x\n}\n", Eol::Normalize);
    let mut input = InternedInput {
        before: Vec::new(),
        after: Vec::new(),
        interner: Interner::new(8),
    };
    input.update_before(keys(&old, Whitespace::IgnoreAll));
    input.update_after(keys(&new, Whitespace::IgnoreAll));
    let indents = Indents::of(&input, &old, &new);
    let level = |index: usize| indents.level(input.before[index]);
    // `fn a() {` and `}` are flush left; `x` is indented, though what the
    // lines are compared by has no indentation left.
    assert_eq!(
        level(0),
        IndentLevel::for_ascii_line(b"fn a() {".iter().copied(), 8)
    );
    assert_ne!(level(1), level(0));
    assert_eq!(
        level(1),
        IndentLevel::for_ascii_line(b"    x".iter().copied(), 8)
    );
    assert_eq!(level(2), level(0));
    // The same token in the new text is read as the first line that had it.
    assert_eq!(indents.level(input.after[1]), level(1));
}
