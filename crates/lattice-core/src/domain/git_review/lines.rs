//! Lines and the changes between two texts: spans, sides, the text diff one
//! adapter computes for every consumer, and the line map anchors move by.

use super::error::{DomainResult, GitReviewError};

/// A text's lines without their terminators. A line ends at `\n`, and a
/// `\r` just before that `\n` belongs to the terminator; any other `\r` is
/// text, including one at the very end of an unterminated last line. A final
/// terminator doesn't start another line: `"a\nb\n"` and `"a\nb"` are both two
/// lines, and `""` is none. Every line number in a review counts lines this
/// way, in the diff adapter, the anchors and the editor alike.
pub fn text_lines(text: &str) -> impl Iterator<Item = &str> {
    let ends_with_newline = text.ends_with('\n');
    let mut parts = text.split_terminator('\n').peekable();
    std::iter::from_fn(move || {
        let part = parts.next()?;
        // Every part but the last was followed by a `\n`; the last one was
        // only if the text ends with one.
        let terminated = ends_with_newline || parts.peek().is_some();
        Some(if terminated {
            part.strip_suffix('\r').unwrap_or(part)
        } else {
            part
        })
    })
}

/// How many lines [`text_lines`] gives, saturating at `u32::MAX`.
pub fn line_count(text: &str) -> u32 {
    u32::try_from(text_lines(text).count()).unwrap_or(u32::MAX)
}

/// Which version of a file: the old one or the new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    Base,
    Head,
}

impl Side {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Head => "head",
        }
    }

    pub fn parse(value: &str) -> DomainResult<Self> {
        match value {
            "base" => Ok(Self::Base),
            "head" => Ok(Self::Head),
            other => Err(GitReviewError::UnknownValue {
                kind: "side",
                value: other.to_owned(),
            }),
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::Base => Self::Head,
            Self::Head => Self::Base,
        }
    }
}

/// Lines `start ..= start + count - 1`, 1-based. `count: 0` is the empty side
/// of a pure insertion or deletion, with `start` the line it sits before
/// (one past the last line at the end of a file).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LineSpan {
    start: u32,
    count: u32,
}

impl LineSpan {
    /// The first line of a file: where a comment on a whole file sits.
    pub const FIRST_LINE: Self = Self { start: 1, count: 1 };

    pub fn new(start: u32, count: u32) -> DomainResult<Self> {
        if start == 0 || start.checked_add(count).is_none() {
            return Err(GitReviewError::InvalidLineSpan { start, count });
        }
        Ok(Self { start, count })
    }

    /// Lines `first ..= last`; at least one line.
    pub fn lines(first: u32, last: u32) -> DomainResult<Self> {
        if first == 0 || last < first {
            return Err(GitReviewError::InvalidLineSpan {
                start: first,
                count: last.saturating_sub(first).saturating_add(1),
            });
        }
        Self::new(first, last - first + 1)
    }

    pub const fn start(self) -> u32 {
        self.start
    }

    pub const fn count(self) -> u32 {
        self.count
    }

    pub const fn is_empty(self) -> bool {
        self.count == 0
    }

    /// The last line; `None` for an empty span.
    pub const fn last(self) -> Option<u32> {
        if self.count == 0 {
            None
        } else {
            Some(self.start + self.count - 1)
        }
    }

    /// One past the last line.
    pub const fn end_exclusive(self) -> u32 {
        self.start + self.count
    }

    pub const fn contains(self, line: u32) -> bool {
        line >= self.start && line < self.start + self.count
    }

    /// Whether every line lies in a text of `line_count` lines.
    pub const fn fits(self, line_count: u32) -> bool {
        if self.count == 0 {
            self.start <= line_count.saturating_add(1)
        } else {
            self.start + self.count - 1 <= line_count
        }
    }

    pub fn iter(self) -> impl Iterator<Item = u32> {
        self.start..self.start + self.count
    }
}

/// A token-level edit inside one changed line pair. Columns are UTF-16 code
/// units, half-open, so they are an editor's offsets without conversion; the
/// diff adapter, which holds the texts, converts once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineEdit {
    pub old_line: u32,
    pub old_from: u32,
    pub old_to: u32,
    pub new_line: u32,
    pub new_from: u32,
    pub new_to: u32,
}

/// One changed block: lines `old` of the old text became lines `new` of the
/// new text. Either side may be empty (a pure insertion or deletion).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineChange {
    pub old: LineSpan,
    pub new: LineSpan,
    pub inline: Vec<InlineEdit>,
}

/// The line changes between two texts, in order, with their totals.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextDiff {
    pub changes: Vec<LineChange>,
    pub added: u32,
    pub removed: u32,
    /// Every change disappears when whitespace is ignored.
    pub whitespace_only: bool,
}

impl TextDiff {
    /// The unchanged lines between the changes, for texts of `old_lines`
    /// and `new_lines` lines. Exact only when the diff was computed with
    /// [`DiffOptions::EXACT`]; a diff that ignores whitespace maps a line
    /// whose whitespace changed as unchanged.
    pub fn line_map(&self, old_lines: u32, new_lines: u32) -> DomainResult<LineMap> {
        LineMap::from_changes(&self.changes, old_lines, new_lines)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Whitespace {
    Exact,
    #[default]
    IgnoreTrailing,
    IgnoreAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Eol {
    Exact,
    #[default]
    Normalize,
}

/// How two texts are compared. The default ignores trailing whitespace and
/// line-ending differences, so a CRLF-only change doesn't read as a rewrite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DiffOptions {
    pub whitespace: Whitespace,
    pub eol: Eol,
}

impl DiffOptions {
    /// Byte-for-byte lines, terminators included: how a forge compares them.
    /// Anchors compare through `TextDiffPort::line_map` instead, which counts
    /// a line as surviving when only its terminator changed.
    pub const EXACT: Self = Self {
        whitespace: Whitespace::Exact,
        eol: Eol::Exact,
    };
}

/// A run of `len` unchanged lines: old `old_start ..` is new `new_start ..`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRun {
    pub old_start: u32,
    pub new_start: u32,
    pub len: u32,
}

/// For each old line, the new line it became if it survived unchanged, as a
/// run-length list in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineMap {
    runs: Vec<LineRun>,
}

impl LineMap {
    /// Runs in increasing order on both sides, none empty or overlapping.
    pub fn from_runs(runs: Vec<LineRun>) -> DomainResult<Self> {
        let mut old_end = 1u32;
        let mut new_end = 1u32;
        for run in &runs {
            if run.len == 0 || run.old_start < old_end || run.new_start < new_end {
                return Err(GitReviewError::InvalidLineMap);
            }
            old_end = run
                .old_start
                .checked_add(run.len)
                .ok_or(GitReviewError::InvalidLineMap)?;
            new_end = run
                .new_start
                .checked_add(run.len)
                .ok_or(GitReviewError::InvalidLineMap)?;
        }
        Ok(Self { runs })
    }

    /// The gaps between `changes` (in order, as a diff gives them) in texts of
    /// `old_lines` and `new_lines` lines.
    pub fn from_changes(
        changes: &[LineChange],
        old_lines: u32,
        new_lines: u32,
    ) -> DomainResult<Self> {
        let mut runs = Vec::new();
        let mut old_next = 1u32;
        let mut new_next = 1u32;
        for change in changes {
            let old_len = change.old.start().checked_sub(old_next);
            let new_len = change.new.start().checked_sub(new_next);
            match (old_len, new_len) {
                (Some(old_len), Some(new_len)) if old_len == new_len => {
                    if old_len > 0 {
                        runs.push(LineRun {
                            old_start: old_next,
                            new_start: new_next,
                            len: old_len,
                        });
                    }
                }
                _ => return Err(GitReviewError::InvalidLineMap),
            }
            old_next = change.old.end_exclusive();
            new_next = change.new.end_exclusive();
        }
        let old_rest = old_lines
            .checked_add(1)
            .and_then(|end| end.checked_sub(old_next));
        let new_rest = new_lines
            .checked_add(1)
            .and_then(|end| end.checked_sub(new_next));
        match (old_rest, new_rest) {
            (Some(old_rest), Some(new_rest)) if old_rest == new_rest => {
                if old_rest > 0 {
                    runs.push(LineRun {
                        old_start: old_next,
                        new_start: new_next,
                        len: old_rest,
                    });
                }
            }
            _ => return Err(GitReviewError::InvalidLineMap),
        }
        Self::from_runs(runs)
    }

    /// Everything unchanged: a text compared with itself. A text of
    /// `u32::MAX` lines or more is mapped as one of `u32::MAX - 1`: a run's end
    /// is `start + len`, and one line fewer keeps it a number.
    pub fn identity(lines: u32) -> Self {
        let lines = lines.min(u32::MAX - 1);
        Self {
            runs: (lines > 0)
                .then_some(LineRun {
                    old_start: 1,
                    new_start: 1,
                    len: lines,
                })
                .into_iter()
                .collect(),
        }
    }

    pub fn runs(&self) -> &[LineRun] {
        &self.runs
    }

    /// The new line old line `old` became, if it survived unchanged.
    pub fn new_line(&self, old: u32) -> Option<u32> {
        let index = self
            .runs
            .partition_point(|run| run.old_start + run.len <= old);
        let run = self.runs.get(index)?;
        (old >= run.old_start).then(|| run.new_start + (old - run.old_start))
    }

    /// The old line new line `new` was, if it is unchanged.
    pub fn old_line(&self, new: u32) -> Option<u32> {
        let index = self
            .runs
            .partition_point(|run| run.new_start + run.len <= new);
        let run = self.runs.get(index)?;
        (new >= run.new_start).then(|| run.old_start + (new - run.new_start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u32, count: u32) -> LineSpan {
        LineSpan::new(start, count).unwrap()
    }

    #[test]
    fn lines_split_on_newline_with_an_optional_carriage_return() {
        assert_eq!(text_lines("").count(), 0);
        assert_eq!(text_lines("\n").collect::<Vec<_>>(), vec![""]);
        assert_eq!(text_lines("a\r\nb\n").collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(text_lines("a\nb").collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(
            text_lines("a\n\nb\n\n").collect::<Vec<_>>(),
            vec!["a", "", "b", ""]
        );
        assert_eq!(text_lines("a\rb").collect::<Vec<_>>(), vec!["a\rb"]);
        assert_eq!(line_count("x\ny\n"), 2);
    }

    #[test]
    fn a_carriage_return_is_a_terminator_only_before_a_newline() {
        // Only a `\r` that a `\n` follows is stripped. At the end of an
        // unterminated last line it is text, so `"a\r"` is not `"a"`.
        for (text, lines) in [
            ("a\nb\r", vec!["a", "b\r"]),
            ("a\r", vec!["a\r"]),
            ("a\r\n", vec!["a"]),
            ("\r", vec!["\r"]),
            ("\r\n", vec![""]),
            ("a\r\r\n", vec!["a\r"]),
            ("a\r\nb", vec!["a", "b"]),
            ("a\r\n\r", vec!["a", "\r"]),
            ("a\r\n\r\n", vec!["a", ""]),
        ] {
            assert_eq!(text_lines(text).collect::<Vec<_>>(), lines, "{text:?}");
            assert_eq!(
                line_count(text),
                u32::try_from(lines.len()).unwrap(),
                "{text:?}"
            );
        }
        assert_ne!(
            text_lines("a\r").collect::<Vec<_>>(),
            text_lines("a").collect::<Vec<_>>()
        );
    }

    #[test]
    fn spans_are_one_based() {
        assert!(LineSpan::new(0, 1).is_err());
        assert!(LineSpan::lines(3, 2).is_err());
        let s = LineSpan::lines(10, 12).unwrap();
        assert_eq!((s.start(), s.count(), s.last()), (10, 3, Some(12)));
        assert!(s.contains(12) && !s.contains(13));
        assert!(s.fits(12) && !s.fits(11));
        assert!(span(5, 0).fits(4) && !span(6, 0).fits(4));
        assert_eq!(span(5, 0).last(), None);
    }

    #[test]
    fn line_map_follows_the_gaps_between_changes() {
        // old: a b c d e   new: a X c d Y Z e
        let changes = vec![
            LineChange {
                old: span(2, 1),
                new: span(2, 1),
                inline: vec![],
            },
            LineChange {
                old: span(5, 0),
                new: span(5, 2),
                inline: vec![],
            },
        ];
        let map = LineMap::from_changes(&changes, 5, 7).unwrap();
        assert_eq!(map.new_line(1), Some(1));
        assert_eq!(map.new_line(2), None);
        assert_eq!(map.new_line(3), Some(3));
        assert_eq!(map.new_line(4), Some(4));
        assert_eq!(map.new_line(5), Some(7));
        assert_eq!(map.new_line(6), None);
        assert_eq!(map.old_line(7), Some(5));
        assert_eq!(map.old_line(5), None);
    }

    #[test]
    fn line_map_refuses_changes_that_disagree_with_the_texts() {
        let changes = vec![LineChange {
            old: span(2, 1),
            new: span(3, 1),
            inline: vec![],
        }];
        assert_eq!(
            LineMap::from_changes(&changes, 3, 3),
            Err(GitReviewError::InvalidLineMap)
        );
        assert!(LineMap::from_runs(vec![
            LineRun {
                old_start: 3,
                new_start: 3,
                len: 2
            },
            LineRun {
                old_start: 4,
                new_start: 6,
                len: 1
            },
        ])
        .is_err());
    }

    #[test]
    fn identity_of_the_most_lines_still_maps_without_overflow() {
        let map = LineMap::identity(u32::MAX);
        assert_eq!(map.new_line(1), Some(1));
        assert_eq!(map.new_line(u32::MAX - 1), Some(u32::MAX - 1));
        assert_eq!(map.new_line(u32::MAX), None);
        assert_eq!(map.old_line(u32::MAX), None);
    }

    #[test]
    fn identity_maps_every_line_to_itself() {
        let map = LineMap::identity(3);
        assert_eq!(
            (1..=3).map(|l| map.new_line(l)).collect::<Vec<_>>(),
            vec![Some(1), Some(2), Some(3)]
        );
        assert_eq!(map.new_line(4), None);
        assert!(LineMap::identity(0).runs().is_empty());
    }
}
