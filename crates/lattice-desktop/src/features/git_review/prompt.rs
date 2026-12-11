//! What a review turn tells the model about the change (design §10.4, §10.5).
//!
//! One block, in this order: what is compared and how big it is, a note when
//! the folder's files are not the reviewed head, the changed files, the file
//! in focus as a diff (the selected lines first), the open discussions, the
//! versions already named, and the rules for pointing at lines. Every cut is
//! said, never silent: a list that stops says how many it left out, and a
//! diff that stops says where to read on.
//!
//! This module only lays text out within a budget. What goes in it (the
//! round, the filter, the diff, the discussions) is gathered by the turn
//! (`turn.rs`) and arrives as finished facts.

use lattice_core::application::contracts::git_review::{FileChangeDto, HiddenCountDto, ViewedDto};
use lattice_core::application::ports::turn_source::TurnSourcePolicy;
use lattice_core::domain::git_review::{
    ChangeKind, CommitId, ComparisonSpec, HiddenReason, RangeHead,
};

mod focus;

pub(super) use focus::{Focus, FocusBody};

/// The template a review turn's context travels in. Unlike the
/// document-answer template it does not ask for a citation on every
/// statement: explaining a change draws on what no passage holds.
pub(crate) const REVIEW_TEMPLATE: &str = "Answer the user's question about the change they are reviewing beside this chat: \
     what it does, whether it is right, how it fits the code around it, and what to improve. Explain from the change, \
     the files and what you know; teaching how the code works, or a concept it uses, needs no source and no \
     citation. Point at the change's code by the bracketed name of a version of a file and its lines, as the review's rules below describe. \
     Bracketed labels like [s1] belong only to the labelled library or web passages in this message: put \
     one after a claim such a passage supports, and never on these instructions or on your own \
     explanation; the versions of the reviewed files have names like [r2], and the folder's files like [f2], given where a file is shown.\n\nContext:\n{context}\n\nQuestion: {question}\n\nAnswer:";

/// How a turn treats the review. The question is about the change on screen,
/// so the library is searched only when the user turns it on, and the web
/// only when they ask; a review reads two versions plus history per file, so
/// it gets more rounds than a folder (10); and only cited sentences are
/// claims about sources, since explaining code draws on what no passage holds.
pub(crate) const REVIEW_POLICY: TurnSourcePolicy = TurnSourcePolicy {
    routes_to_library: false,
    offers_library_tools: false,
    infers_intent: false,
    verifies_cited_only: true,
    drops_session_talk: false,
    tool_rounds: 16,
    evidence_template: Some(REVIEW_TEMPLATE),
};

/// The review block's share of the source's room, in percent; the folder's
/// block, which holds only its top level and its rules, gets the rest.
pub(super) const BLOCK_SHARE_PERCENT: usize = 60;

/// Changed files named in the block before the rest are counted instead.
pub(super) const FILES_LISTED: usize = 150;

/// The longest a discussion's quoted comment is, in characters.
const QUOTED_COMMENT_CHARS: usize = 160;

/// Room kept for the headings and the blank lines between sections.
const FRAMING_CHARS: usize = 160;

/// A commit as the block names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommitLabel {
    pub id: CommitId,
    pub subject: Option<String>,
}

impl CommitLabel {
    fn text(&self) -> String {
        match self
            .subject
            .as_deref()
            .filter(|subject| !subject.is_empty())
        {
            Some(subject) => format!("`{}` {subject}", self.id.short()),
            None => format!("`{}`", self.id.short()),
        }
    }
}

/// What the first section says about the comparison.
pub(super) struct Ends {
    pub asked: ComparisonSpec,
    /// What the base is called when the comparison does not say: the
    /// repository's default branch.
    pub default_branch: Option<String>,
    /// The commit the base is (the merge base, for a branch); none for the
    /// empty tree and for the staged files.
    pub base: Option<CommitLabel>,
    /// The commit the head is, when it is one.
    pub head: Option<CommitLabel>,
    /// Commits between the two, when both are commits.
    pub commits: Option<u32>,
}

/// What a filter did to the round's list.
pub(super) struct FilterNote {
    pub shown: u32,
    pub hidden: Vec<(HiddenReason, u32)>,
}

/// The first section's facts.
pub(super) struct Header {
    pub title: String,
    pub repository: String,
    pub ends: Ends,
    pub files: u32,
    pub added: u32,
    pub removed: u32,
    /// Some files' lines are still to be counted.
    pub stats_pending: bool,
    /// The change set hit a bound, so the list is not all of it.
    pub truncated: bool,
    pub round: u32,
    /// The round it is compared with, and how many files changed since.
    pub since: Option<(u32, u32)>,
    pub filter: Option<FilterNote>,
}

impl Header {
    pub(super) fn text(&self) -> String {
        let mut out = format!(
            "Reviewing \"{}\" in {}: {}. {} {} changed, +{} −{}",
            self.title,
            self.repository,
            describe(&self.ends),
            self.files,
            plural(self.files, "file", "files"),
            self.added,
            self.removed,
        );
        if self.stats_pending {
            out.push_str(" so far (some files' lines are not counted yet)");
        }
        out.push('.');
        if self.truncated {
            out.push_str(
                " The change set was too large to list whole, so the files below are not all of it.",
            );
        }
        if let Some(filter) = &self.filter {
            out.push_str(&format!(" The user's filter shows {}", filter.shown));
            match hidden_text(&filter.hidden) {
                Some(hidden) => out.push_str(&format!(": {hidden} are hidden.")),
                None => out.push_str(": nothing is hidden."),
            }
        }
        out.push_str(&format!(" Round {}", self.round));
        if let Some((round, files)) = self.since {
            out.push_str(&format!(
                "; since round {round}, {files} {} changed",
                plural(files, "file", "files")
            ));
        }
        out.push('.');
        out
    }
}

fn plural(count: u32, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 {
        one
    } else {
        many
    }
}

/// `main (`a1b2c3d` Merge #677) → feat/review (`d4e5f6a`, 3 commits)`.
fn describe(ends: &Ends) -> String {
    let base = |name: Option<&str>| match (&ends.base, name) {
        (Some(commit), Some(name)) => format!("{name} ({})", commit.text()),
        (Some(commit), None) => commit.text(),
        (None, Some(name)) => name.to_owned(),
        (None, None) => "the empty tree".to_owned(),
    };
    let head = |name: Option<&str>| {
        let counted = ends.commits.map_or_else(String::new, |count| {
            format!(", {count} {}", plural(count, "commit", "commits"))
        });
        match (&ends.head, name) {
            (Some(commit), Some(name)) => format!("{name} (`{}`{counted})", commit.id.short()),
            (Some(commit), None) => format!("`{}`{counted}", commit.id.short()),
            (None, Some(name)) => name.to_owned(),
            (None, None) => "the files on disk".to_owned(),
        }
    };
    let at_head = || {
        ends.base.as_ref().map_or_else(
            || "a repository with no commits yet".to_owned(),
            CommitLabel::text,
        )
    };
    match &ends.asked {
        ComparisonSpec::Uncommitted { untracked } => format!(
            "the files on disk{} against HEAD ({})",
            if *untracked {
                ", new files included,"
            } else {
                ""
            },
            at_head()
        ),
        ComparisonSpec::Staged => format!("the staged files against HEAD ({})", at_head()),
        ComparisonSpec::Unstaged { .. } => "the files on disk against the staged files".to_owned(),
        ComparisonSpec::Branch {
            head: named,
            base: given,
        } => {
            let name = given
                .as_ref()
                .map(|base| base.as_str())
                .or(ends.default_branch.as_deref())
                .or(Some("the default branch"));
            format!("{} → {}", base(name), head(Some(named.as_str())))
        }
        ComparisonSpec::Commit { commit } => format!(
            "commit {} against its first parent ({})",
            head(Some(commit.as_str())),
            base(None)
        ),
        ComparisonSpec::Range {
            base: from,
            head: to,
            ..
        } => {
            let to = match to {
                RangeHead::Rev(rev) => head(Some(rev.as_str())),
                RangeHead::Worktree => "the files on disk".to_owned(),
            };
            format!("{} → {to}", base(Some(from.as_str())))
        }
        ComparisonSpec::ChangeRequest(_) => format!("{} → {}", base(None), head(None)),
    }
}

/// Reasons that read as a kind of file ("6 generated and 3 viewed files");
/// the others say where a file stands ("2 files outside its path patterns").
fn names_a_kind(reason: HiddenReason) -> bool {
    matches!(
        reason,
        HiddenReason::Generated | HiddenReason::Viewed | HiddenReason::WhitespaceOnly
    )
}

fn hidden_label(reason: HiddenReason) -> &'static str {
    match reason {
        HiddenReason::Status => "of other kinds of change",
        HiddenReason::Path => "outside its path patterns",
        HiddenReason::PathText => "not matching its path text",
        HiddenReason::Language => "in other languages",
        HiddenReason::Generated => "generated",
        HiddenReason::WhitespaceOnly => "whitespace-only",
        HiddenReason::Viewed => "viewed",
        HiddenReason::NoDiscussions => "without discussions",
        HiddenReason::NoUnresolved => "without open discussions",
    }
}

/// What a list's `hidden_by` says, as reasons with their counts; a reason
/// this build does not know is left out.
pub(super) fn hidden_counts(hidden: &[HiddenCountDto]) -> Vec<(HiddenReason, u32)> {
    hidden
        .iter()
        .filter_map(|hidden| {
            HiddenReason::parse(&hidden.reason)
                .ok()
                .map(|reason| (reason, hidden.count))
        })
        .collect()
}

/// `6 generated and 3 viewed files`; `None` when nothing is hidden.
pub(super) fn hidden_text(hidden: &[(HiddenReason, u32)]) -> Option<String> {
    let counted: Vec<(HiddenReason, u32)> = hidden
        .iter()
        .copied()
        .filter(|(_, count)| *count > 0)
        .collect();
    let kinds: Vec<(HiddenReason, u32)> = counted
        .iter()
        .copied()
        .filter(|(reason, _)| names_a_kind(*reason))
        .collect();
    let mut parts: Vec<String> = Vec::new();
    if !kinds.is_empty() {
        let total: u32 = kinds.iter().map(|(_, count)| *count).sum();
        let words: Vec<String> = kinds
            .iter()
            .map(|(reason, count)| format!("{count} {}", hidden_label(*reason)))
            .collect();
        parts.push(format!(
            "{} {}",
            join_and(&words)?,
            plural(total, "file", "files")
        ));
    }
    for (reason, count) in counted.iter().filter(|(reason, _)| !names_a_kind(*reason)) {
        parts.push(format!(
            "{count} {} {}",
            plural(*count, "file", "files"),
            hidden_label(*reason)
        ));
    }
    join_and(&parts)
}

/// `a`, `a and b`, `a, b and c`; `None` for nothing.
fn join_and(parts: &[String]) -> Option<String> {
    match parts.split_last()? {
        (last, []) => Some(last.clone()),
        (last, rest) => Some(format!("{} and {last}", rest.join(", "))),
    }
}

/// The note that the folder's files are not the reviewed head. `checked_out`
/// says what is: "where `main` is checked out".
pub(super) fn working_tree_note(checked_out: &str) -> String {
    format!(
        "The folder tools read the files on disk, {checked_out}, not the reviewed head. \
         Use read_version to read the head."
    )
}

/// One changed file as a line: `M src/a.rs +12 −3 [viewed]`.
pub(super) fn file_line(file: &FileChangeDto) -> String {
    let kind = ChangeKind::from(file.status);
    let mut out = format!("{} ", kind.letter());
    match (&file.old_path, kind) {
        (Some(old), ChangeKind::Renamed | ChangeKind::Copied) => {
            out.push_str(&format!("{old} → {}", file.path));
        }
        _ => out.push_str(&file.path),
    }
    if let Some(similarity) = file.similarity {
        out.push_str(&format!(" {similarity}%"));
    }
    match (file.binary, file.added, file.removed) {
        (true, _, _) => out.push_str(" binary"),
        (false, Some(added), Some(removed)) => out.push_str(&format!(" +{added} −{removed}")),
        _ => {}
    }
    match file.viewed {
        ViewedDto::Yes => out.push_str(" [viewed]"),
        ViewedDto::ChangedSince => out.push_str(" [changed since viewed]"),
        ViewedDto::No => {}
    }
    if let Some(reason) = &file.generated {
        out.push_str(&format!(" [generated: {reason}]"));
    }
    match file.open_discussions {
        0 => {}
        1 => out.push_str(" [1 open discussion]"),
        count => out.push_str(&format!(" [{count} open discussions]")),
    }
    out
}

/// One open discussion in the block.
pub(super) struct DiscussionNote {
    /// `[k3]`.
    pub handle: String,
    /// `[r2:11-12]`, or a plain place for one whose lines are not in this
    /// round.
    pub place: String,
    /// `must_fix`.
    pub kind: String,
    /// `you`, `an assistant draft`.
    pub author: String,
    /// The first comment's text.
    pub body: String,
    pub replies: usize,
}

impl DiscussionNote {
    pub(super) fn line(&self) -> String {
        let first = self.body.lines().next().unwrap_or_default().trim();
        let quoted = if first.chars().count() > QUOTED_COMMENT_CHARS {
            let mut cut: String = first.chars().take(QUOTED_COMMENT_CHARS).collect();
            cut.push('…');
            cut
        } else {
            first.to_owned()
        };
        let replies = match self.replies {
            0 => String::new(),
            1 => " · 1 reply".to_owned(),
            count => format!(" · {count} replies"),
        };
        format!(
            "{} {} {} ({}): \"{quoted}\"{replies}",
            self.handle, self.place, self.kind, self.author
        )
    }
}

/// What a block is made of, section by section.
pub(super) struct Sections {
    pub header: String,
    pub working_tree: Option<String>,
    /// The changed files the filter shows, as lines.
    pub files: Vec<String>,
    pub focus: Option<Focus>,
    pub discussions: Vec<DiscussionNote>,
    /// The versions this conversation has named, newest first, as lines.
    pub named: Vec<String>,
    /// The folder's tools are offered beside the review's.
    pub folder_tools: bool,
    pub tools_offered: bool,
}

/// `lines`, one per row, within `budget` characters, and a closing line
/// saying how many were left out, counting `extra` more that were never
/// given. Empty when there are none.
fn fit(lines: &[String], extra: usize, budget: usize, closing: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    let mut shown = 0usize;
    for (at, line) in lines.iter().enumerate() {
        let after = lines.len().saturating_sub(at + 1).saturating_add(extra);
        let reserve = if after == 0 {
            0
        } else {
            closing(after).len() + 1
        };
        if out.len() + line.len() + 1 + reserve > budget {
            break;
        }
        out.push_str(line);
        out.push('\n');
        shown += 1;
    }
    let left = lines.len().saturating_sub(shown).saturating_add(extra);
    if left > 0 {
        out.push_str(&closing(left));
        out.push('\n');
    }
    out
}

fn rules(tools_offered: bool, folder_tools: bool) -> String {
    let reading = if tools_offered {
        "Read the change with review_files, review_diff and read_version rather than guessing at \
         what changed; review_history, show_commit and blame_lines say when and why."
    } else {
        "You cannot call tools this turn. Answer from what is shown here, and say so when the \
         answer needs code you have not seen."
    };
    let mut out = format!(
        "How to answer about the change:\n\
         - {reading}\n\
         - Point at lines of a version of a file by its bracketed name and the lines, like \
         [r2:11-12], or [r2:11] for one line. The head version ([r2]) is the code after the \
         change; the base version ([r1]) is what it was before, so point at the base for lines the \
         change removed. The user sees each one as a link that opens the file there. Only point at \
         lines you have actually seen.\n\
         - The user's library and the web are outside knowledge: cite those with their own \
         bracketed labels like [s1] only when labelled passages from them appear in this message."
    );
    if folder_tools {
        out.push_str(
            "\n- The folder's tools read the files on disk, whose names look like [f2]; point at \
             their lines the same way.",
        );
    }
    if tools_offered {
        out.push_str(
            "\n- When the user asks you to review the change or to comment on it, draft comments \
             with propose_comment. Each is a draft the user accepts or dismisses, so write it for \
             them: anchor it to lines you have read, and quote code in backticks only if those \
             lines hold it. Draft comments only when asked. reply_to_discussion drafts a reply in \
             a discussion, which a bracketed name like [k3] gives.",
        );
    }
    out
}

/// A titled section after a blank line; nothing when it is empty.
fn section(out: &mut String, heading: &str, body: &str) {
    if body.trim().is_empty() {
        return;
    }
    out.push_str("\n\n");
    out.push_str(heading);
    out.push_str(body.trim_end());
}

/// The review block within `max_chars`. The header, the working-tree note and
/// the rules are always there; the rest takes what room they leave: the
/// discussions at most a quarter of it and the diff at most half of the
/// block.
pub(super) fn render(sections: &Sections, max_chars: usize) -> String {
    let rules = rules(sections.tools_offered, sections.folder_tools);
    let mut top = sections.header.clone();
    if let Some(note) = &sections.working_tree {
        top.push('\n');
        top.push_str(note);
    }
    let room = max_chars.saturating_sub(top.len() + rules.len() + FRAMING_CHARS);

    let discussions: Vec<String> = sections
        .discussions
        .iter()
        .map(DiscussionNote::line)
        .collect();
    let discussions_text = fit(&discussions, 0, room / 4, |left| {
        let noun = if left == 1 {
            "discussion"
        } else {
            "discussions"
        };
        if sections.tools_offered {
            format!("[{left} more open {noun} not shown; list_discussions lists them.]")
        } else {
            format!("[{left} more open {noun} not shown.]")
        }
    });
    let mut left = room.saturating_sub(discussions_text.len());

    let focus_text = sections
        .focus
        .as_ref()
        .map(|focus| focus.text((max_chars / 2).min(left), sections.tools_offered))
        .unwrap_or_default();
    left = left.saturating_sub(focus_text.len());

    let listed = sections.files.len().min(FILES_LISTED);
    let named_files = sections.files.get(..listed).unwrap_or_default();
    let unnamed = sections.files.len().saturating_sub(listed);
    // Room is kept for the versions' list, which is the smallest of the
    // sections and the one the model reads its handles from.
    let files_text = fit(named_files, unnamed, left * 3 / 4, |left| {
        if sections.tools_offered {
            format!("[and {left} more; review_files lists them.]")
        } else {
            format!("[and {left} more.]")
        }
    });
    left = left.saturating_sub(files_text.len());

    let named_text = fit(&sections.named, 0, left, |left| {
        format!("[{left} more named versions not shown.]")
    });

    let mut out = top;
    section(&mut out, "Changed files:\n", &files_text);
    if !focus_text.is_empty() {
        out.push_str("\n\n");
        out.push_str(&focus_text);
    }
    section(&mut out, "Open discussions:\n", &discussions_text);
    section(
        &mut out,
        "Versions named so far in this conversation:\n",
        &named_text,
    );
    out.push_str("\n\n");
    out.push_str(&rules);
    out
}

#[cfg(test)]
mod tests;
