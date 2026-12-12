//! The file in focus, as the review block shows it: its two versions' names,
//! what the user selected, and its diff, the selected lines first.

use crate::features::git_review::notes::{clipped, one_line, NAME_CHARS};
use crate::features::git_review::unified::{self, Hunk, LINE_CHARS};
use lattice_core::application::contracts::git_review::LineChangeDto;
use lattice_core::domain::git_review::{text_lines, LineSpan, RepoPath, Side};

/// `lines 11–12`, `line 11`.
fn lines_text(span: LineSpan) -> String {
    match span.last() {
        Some(last) if last > span.start() => format!("lines {}–{last}", span.start()),
        _ => format!("line {}", span.start()),
    }
}

/// The file in focus: its two versions' names, what the user selected, and
/// its diff.
pub(in crate::features::git_review) struct Focus {
    pub path: RepoPath,
    /// `[r1]`, when the file has a base.
    pub base: Option<String>,
    /// `[r2]`, when the file has a head.
    pub head: Option<String>,
    pub side: Side,
    pub selection: Option<LineSpan>,
    pub body: FocusBody,
}

pub(in crate::features::git_review) enum FocusBody {
    Diff {
        base: String,
        head: String,
        changes: Vec<LineChangeDto>,
    },
    /// Why there is no diff to show: binary, too large, not text.
    NoText(String),
}

impl Focus {
    /// The section within `budget` characters. The selection's own hunks come
    /// first, then the rest of the file's diff while room remains.
    pub(super) fn text(&self, budget: usize, tools_offered: bool) -> String {
        let versions = match (&self.base, &self.head) {
            (Some(base), Some(head)) => format!("base {base} head {head}"),
            (Some(base), None) => format!("base {base} (deleted: it has no head)"),
            (None, Some(head)) => format!("head {head} (added: it has no base)"),
            (None, None) => String::new(),
        };
        let mut out = format!(
            "In focus: {}: {versions}",
            one_line(self.path.as_str(), NAME_CHARS)
        );
        if let Some(selection) = self.selection {
            let side = match self.side {
                Side::Base => "base",
                Side::Head => "head",
            };
            out.push_str(&format!(
                "\nThe user selected {} of the {side} version.",
                lines_text(selection)
            ));
        }
        let (base, head, changes) = match &self.body {
            FocusBody::NoText(reason) => {
                out.push_str(&format!("\n[{reason}]"));
                return out;
            }
            FocusBody::Diff {
                base,
                head,
                changes,
            } => (base, head, changes),
        };
        let hunks = unified::hunks(base, head, changes);
        if hunks.is_empty() {
            out.push_str("\n[This file's text is unchanged, so there is no diff to show.]");
        }
        let wanted = |hunk: &Hunk| {
            self.selection.is_some_and(|selection| {
                let last = selection.last().unwrap_or_else(|| selection.start());
                match self.side {
                    Side::Head => hunk.touches_head(selection.start(), last),
                    Side::Base => hunk.touches_base(selection.start(), last),
                }
            })
        };
        let (selected, others): (Vec<usize>, Vec<usize>) =
            (0..hunks.len()).partition(|at| hunks.get(*at).is_some_and(wanted));
        if self.selection.is_some() && selected.is_empty() {
            out.push('\n');
            out.push_str(
                self.outside_changes(base, head, budget / 3)
                    .trim_end_matches('\n'),
            );
        }
        let mut shown: Vec<(usize, String)> = Vec::new();
        let mut used = out.len();
        let mut cut = false;
        for (rank, at) in selected.iter().chain(&others).enumerate() {
            let Some(hunk) = hunks.get(*at) else { continue };
            let after = hunks.len().saturating_sub(rank + 1);
            let reserve = if after == 0 {
                0
            } else {
                more_note(after, tools_offered).len() + 1
            };
            let text = hunk.text();
            if used + text.len() + 1 + reserve <= budget {
                used += text.len() + 1;
                shown.push((*at, text));
                continue;
            }
            if rank == 0 {
                // A diff is never left out whole: its first block is cut by
                // lines to what fits, and the note says so.
                let room = budget.saturating_sub(used + reserve + 80);
                shown.push((*at, cut_lines(&text, room)));
                cut = true;
            }
            break;
        }
        shown.sort_by_key(|(at, _)| *at);
        for (_, text) in &shown {
            out.push('\n');
            out.push_str(text);
        }
        let left = hunks
            .len()
            .saturating_sub(shown.len())
            .saturating_add(usize::from(cut));
        if left > 0 {
            out.push('\n');
            out.push_str(&if cut {
                cut_note(tools_offered)
            } else {
                more_note(left, tools_offered)
            });
        }
        out
    }

    /// The selected lines when no change touches them: numbered, as the side
    /// reads.
    fn outside_changes(&self, base: &str, head: &str, room: usize) -> String {
        let Some(selection) = self.selection else {
            return String::new();
        };
        let text = match self.side {
            Side::Base => base,
            Side::Head => head,
        };
        let lines: Vec<&str> = text_lines(text).collect();
        let width = unified::number_width(lines.len());
        let mut out = String::from("The selected lines are outside the changes:\n");
        for number in selection.iter() {
            let Some(line) = usize::try_from(number)
                .ok()
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| lines.get(index))
            else {
                break;
            };
            let row = format!("{number:>width$}│ {}\n", clipped(line, LINE_CHARS));
            if out.len() + row.len() > room {
                out.push_str("[The selection goes on; read_version reads the rest.]\n");
                break;
            }
            out.push_str(&row);
        }
        out
    }
}

/// `text` cut after the last whole line that fits `room` characters, with at
/// least its first line.
fn cut_lines(text: &str, room: usize) -> String {
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        if index > 0 && out.len() + line.len() + 1 > room {
            break;
        }
        if index > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

fn more_note(left: usize, tools_offered: bool) -> String {
    let noun = if left == 1 { "block" } else { "blocks" };
    if tools_offered {
        format!("[{left} more changed {noun} not shown; review_diff reads them.]")
    } else {
        format!("[{left} more changed {noun} not shown.]")
    }
}

fn cut_note(tools_offered: bool) -> String {
    if tools_offered {
        "[The rest of this diff is not shown; review_diff reads it.]".to_owned()
    } else {
        "[The rest of this diff is not shown.]".to_owned()
    }
}
