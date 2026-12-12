//! A text diff as the model reads it: hunks of numbered lines, with the line
//! numbers of both versions (design §10.5, §10.6).
//!
//! The diff itself is the backend's one result (`TextDiffPort`); this only
//! lays it out. Context lines show the head's text, which is what an
//! unchanged line reads as when whitespace changes are ignored.
//!
//! ```text
//! @@ base 10–14 · head 10–15 @@
//!   10  10 │ fn x() {
//!   11     │-    let a = 1;
//!       11 │+    let a = 2;
//!       12 │+    log(a);
//! ```

use super::notes::clipped;
use lattice_core::application::contracts::git_review::LineChangeDto;
use lattice_core::domain::git_review::text_lines;

/// Unchanged lines shown around each change.
pub(super) const CONTEXT_LINES: u32 = 3;

/// A minified bundle can put a whole file on one line; past this a line is
/// clipped, so one line cannot spend the whole room of a result.
pub(super) const LINE_CHARS: usize = 600;

/// The narrowest a line-number column is.
const MIN_WIDTH: usize = 4;

/// One block of changes with its context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hunk {
    /// The changed head lines, `lo..=hi`. A deletion has no head line and
    /// counts as the line it sits before.
    pub(super) lo: u32,
    pub(super) hi: u32,
    /// The changed base lines, as `lo` and `hi` are for the head.
    pub(super) base_lo: u32,
    pub(super) base_hi: u32,
    pub(super) header: String,
    pub(super) lines: Vec<String>,
}

impl Hunk {
    /// The hunk as text: its header, then its lines.
    pub(super) fn text(&self) -> String {
        let mut out = self.header.clone();
        for line in &self.lines {
            out.push('\n');
            out.push_str(line);
        }
        out
    }

    /// Whether the hunk changes lines `first..=last` of the head.
    pub(super) fn touches_head(&self, first: u32, last: u32) -> bool {
        self.hi >= first && self.lo <= last
    }

    /// Whether the hunk changes lines `first..=last` of the base.
    pub(super) fn touches_base(&self, first: u32, last: u32) -> bool {
        self.base_hi >= first && self.base_lo <= last
    }
}

/// The hunks of `changes` between the texts `base` and `head`, in order.
pub(super) fn hunks(base: &str, head: &str, changes: &[LineChangeDto]) -> Vec<Hunk> {
    let old: Vec<&str> = text_lines(base).collect();
    let new: Vec<&str> = text_lines(head).collect();
    let width = number_width(old.len().max(new.len()));
    let mut out = Vec::new();
    let mut at = 0;
    while at < changes.len() {
        let mut end = at + 1;
        while let (Some(previous), Some(next)) =
            (changes.get(end.saturating_sub(1)), changes.get(end))
        {
            let between = next
                .old
                .start
                .saturating_sub(previous.old.start.saturating_add(previous.old.count));
            if between > 2 * CONTEXT_LINES {
                break;
            }
            end += 1;
        }
        if let Some(hunk) = changes
            .get(at..end)
            .and_then(|group| hunk_of(group, &old, &new, width))
        {
            out.push(hunk);
        }
        at = end;
    }
    out
}

/// The width a column of line numbers up to `lines` needs.
pub(super) fn number_width(lines: usize) -> usize {
    lines.to_string().len().max(MIN_WIDTH)
}

fn row(old: Option<u32>, new: Option<u32>, marker: char, text: &str, width: usize) -> String {
    let cell = |number: Option<u32>| match number {
        Some(number) => format!("{number:>width$}"),
        None => " ".repeat(width),
    };
    format!(
        "{}{} │{marker}{}",
        cell(old),
        cell(new),
        clipped(text, LINE_CHARS)
    )
}

fn hunk_of(group: &[LineChangeDto], old: &[&str], new: &[&str], width: usize) -> Option<Hunk> {
    let first = group.first()?;
    let last = group.last()?;
    let text_of = |lines: &[&str], number: u32| -> String {
        usize::try_from(number)
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| lines.get(index))
            .copied()
            .unwrap_or_default()
            .to_owned()
    };
    // What is unchanged reads the same on both sides; the head's wording is
    // shown, since a diff that ignores whitespace can leave the base's
    // different.
    let unchanged = |old_no: u32, new_no: u32| {
        row(
            Some(old_no),
            Some(new_no),
            ' ',
            &text_of(new, new_no),
            width,
        )
    };

    let lead = first.old.start.saturating_sub(1).min(CONTEXT_LINES);
    let (old_from, new_from) = (
        first.old.start.saturating_sub(lead),
        first.new.start.saturating_sub(lead),
    );
    let (mut old_no, mut new_no) = (old_from, new_from);
    let mut lines = Vec::new();
    for _ in 0..lead {
        lines.push(unchanged(old_no, new_no));
        old_no += 1;
        new_no += 1;
    }
    for (index, change) in group.iter().enumerate() {
        if index > 0 {
            for _ in 0..change.old.start.saturating_sub(old_no) {
                lines.push(unchanged(old_no, new_no));
                old_no += 1;
                new_no += 1;
            }
        }
        for number in change.old.start..change.old.start.saturating_add(change.old.count) {
            lines.push(row(Some(number), None, '-', &text_of(old, number), width));
        }
        for number in change.new.start..change.new.start.saturating_add(change.new.count) {
            lines.push(row(None, Some(number), '+', &text_of(new, number), width));
        }
        old_no = change.old.start.saturating_add(change.old.count);
        new_no = change.new.start.saturating_add(change.new.count);
    }
    let left = u32::try_from(old.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_sub(old_no);
    for _ in 0..left.min(CONTEXT_LINES) {
        lines.push(unchanged(old_no, new_no));
        old_no += 1;
        new_no += 1;
    }
    let header = format!(
        "@@ base {} · head {} @@",
        span_text(old_from, old_no.saturating_sub(old_from)),
        span_text(new_from, new_no.saturating_sub(new_from)),
    );
    Some(Hunk {
        lo: first.new.start,
        hi: last
            .new
            .start
            .saturating_add(last.new.count.max(1))
            .saturating_sub(1),
        base_lo: first.old.start,
        base_hi: last
            .old
            .start
            .saturating_add(last.old.count.max(1))
            .saturating_sub(1),
        header,
        lines,
    })
}

/// `10–14`, `10` for one line, `none` for no line.
pub(super) fn span_text(first: u32, count: u32) -> String {
    match count {
        0 => "none".to_owned(),
        1 => first.to_string(),
        _ => format!("{first}–{}", first.saturating_add(count) - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::application::contracts::git_review::LineSpanDto;

    fn change(old: (u32, u32), new: (u32, u32)) -> LineChangeDto {
        LineChangeDto {
            old: LineSpanDto {
                start: old.0,
                count: old.1,
            },
            new: LineSpanDto {
                start: new.0,
                count: new.1,
            },
            inline: Vec::new(),
        }
    }

    fn numbered(count: u32) -> String {
        (1..=count).map(|n| format!("line {n}\n")).collect()
    }

    #[test]
    fn a_change_is_shown_with_both_numberings_and_three_lines_of_context() {
        let base = "fn x() {\n    let a = 1;\n    use_it(a);\n}\n";
        let head = "fn x() {\n    let a = 2;\n    log(a);\n    use_it(a);\n}\n";
        let hunks = hunks(base, head, &[change((2, 1), (2, 2))]);

        assert_eq!(hunks.len(), 1);
        assert_eq!(
            hunks[0].text(),
            [
                "@@ base 1–4 · head 1–5 @@",
                "   1   1 │ fn x() {",
                "   2     │-    let a = 1;",
                "       2 │+    let a = 2;",
                "       3 │+    log(a);",
                "   3   4 │     use_it(a);",
                "   4   5 │ }",
            ]
            .join("\n")
        );
        assert_eq!((hunks[0].lo, hunks[0].hi), (2, 3));
        assert_eq!((hunks[0].base_lo, hunks[0].base_hi), (2, 2));
    }

    #[test]
    fn changes_a_few_lines_apart_share_a_hunk_and_far_ones_do_not() {
        let base = numbered(40);
        let mut head_lines: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
        head_lines[4] = "five".to_owned();
        head_lines[8] = "nine".to_owned();
        head_lines[30] = "thirty-one".to_owned();
        let head = head_lines.join("\n") + "\n";
        let changes = [
            change((5, 1), (5, 1)),
            change((9, 1), (9, 1)),
            change((31, 1), (31, 1)),
        ];

        let hunks = hunks(&base, &head, &changes);

        assert_eq!(hunks.len(), 2, "5 and 9 are three lines apart");
        assert_eq!(hunks[0].header, "@@ base 2–12 · head 2–12 @@");
        assert_eq!(hunks[1].header, "@@ base 28–34 · head 28–34 @@");
        assert!(hunks[0].lines.iter().any(|line| line.ends_with("│-line 5")));
        assert!(hunks[0].lines.iter().any(|line| line.ends_with("│+nine")));
        assert!(hunks[1]
            .lines
            .iter()
            .any(|line| line.ends_with("│+thirty-one")));
    }

    #[test]
    fn a_new_file_is_all_additions_and_a_deleted_one_all_removals() {
        let added = hunks("", "a\nb\n", &[change((1, 0), (1, 2))]);
        assert_eq!(
            added[0].text(),
            ["@@ base none · head 1–2 @@", "       1 │+a", "       2 │+b"].join("\n")
        );

        let removed = hunks("a\nb\n", "", &[change((1, 2), (1, 0))]);
        assert_eq!(
            removed[0].text(),
            ["@@ base 1–2 · head none @@", "   1     │-a", "   2     │-b"].join("\n")
        );
        assert_eq!((removed[0].lo, removed[0].hi), (1, 1));
        assert_eq!((removed[0].base_lo, removed[0].base_hi), (1, 2));
    }

    #[test]
    fn a_pure_insertion_at_the_end_has_context_above_only() {
        let hunks = hunks("a\nb\n", "a\nb\nc\n", &[change((3, 0), (3, 1))]);
        assert_eq!(
            hunks[0].text(),
            [
                "@@ base 1–2 · head 1–3 @@",
                "   1   1 │ a",
                "   2   2 │ b",
                "       3 │+c",
            ]
            .join("\n")
        );
    }

    #[test]
    fn a_hunk_says_which_lines_it_changes_on_each_side() {
        let hunks = hunks(&numbered(20), &numbered(20), &[change((10, 2), (10, 3))]);
        let hunk = &hunks[0];
        assert!(hunk.touches_head(12, 12) && hunk.touches_head(1, 10));
        assert!(!hunk.touches_head(13, 20) && !hunk.touches_head(1, 9));
        assert!(hunk.touches_base(11, 11) && !hunk.touches_base(12, 12));
    }

    #[test]
    fn line_numbers_keep_a_column_as_wide_as_the_longest() {
        let long = numbered(12_000);
        let hunks = hunks(&long, &long, &[change((5, 1), (5, 1))]);
        assert!(
            hunks[0].lines[0].starts_with("    2    2 │"),
            "{}",
            hunks[0].lines[0]
        );
        assert_eq!(number_width(12_000), 5);
        assert_eq!(number_width(10), 4);
    }

    #[test]
    fn a_line_longer_than_a_result_can_spare_is_clipped_in_the_diff() {
        let minified = "x".repeat(5_000);
        let hunks = hunks("a\n", &format!("{minified}\n"), &[change((1, 1), (1, 1))]);
        let added = hunks[0]
            .lines
            .iter()
            .find(|line| line.contains("│+"))
            .unwrap();
        assert!(
            added.ends_with(&format!("{}…", "x".repeat(LINE_CHARS))),
            "{added}"
        );
        assert!(added.len() < LINE_CHARS + 40);
    }

    #[test]
    fn spans_read_as_one_line_or_a_range() {
        assert_eq!(span_text(7, 1), "7");
        assert_eq!(span_text(7, 3), "7–9");
        assert_eq!(span_text(7, 0), "none");
    }
}
