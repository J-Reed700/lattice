//! The model's view of a review (design §10.6).
//!
//! Nine tools, offered only on turns of a conversation bound to a review and
//! only to a model that can call tools. They are not in the process-wide
//! function registry: the review is the conversation's, so the review and its
//! round come from the turn and are never read from the arguments. A tool
//! never writes anything but the two that draft, and what those write is a
//! draft the user must accept.
//!
//! Results are plain text, cut to the size the tool loop allows this call, and
//! each one says how to get the rest when it is cut. A refused call is a failed
//! result the model reads and acts on, not an error that ends the turn.

mod blame;
mod change_request;
mod commits;
mod discussing;
mod reading;

use super::notes::within_bytes;
use super::references::ReviewNames;
use super::turn::ReviewTurn;
use lattice_core::application::contracts::tools::explorer::{arg_str, arg_u32};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::shape::Vocabulary;
use lattice_core::application::services::model_contract::tools::Parameters;
use lattice_core::application::services::tool_handles::{Discussion, Resume, SourceResult};
use lattice_core::domain::git_review::{CommentKind, DiscussionState, RepoPath, Side, Whitespace};
use lattice_core::shared::{AppError, Result};
use serde_json::{json, Value};

pub(super) const REVIEW_FILES: &str = "review_files";
pub(super) const REVIEW_DIFF: &str = "review_diff";
pub(super) const READ_VERSION: &str = "read_version";
pub(super) const REVIEW_HISTORY: &str = "review_history";
pub(super) const SHOW_COMMIT: &str = "show_commit";
pub(super) const BLAME_LINES: &str = "blame_lines";
pub(super) const LIST_DISCUSSIONS: &str = "list_discussions";
pub(super) const PROPOSE_COMMENT: &str = "propose_comment";
pub(super) const REPLY_TO_DISCUSSION: &str = "reply_to_discussion";
/// Offered only on turns of a review of a change request (design §11.11).
pub(super) const CHANGE_REQUEST: &str = "change_request";

/// Every review tool, in the order the model is offered them.
const NAMES: [&str; 9] = [
    REVIEW_FILES,
    REVIEW_DIFF,
    READ_VERSION,
    REVIEW_HISTORY,
    SHOW_COMMIT,
    BLAME_LINES,
    LIST_DISCUSSIONS,
    PROPOSE_COMMENT,
    REPLY_TO_DISCUSSION,
];

/// The tools that read the repository's history, which a review with no
/// folder (a change request opened from a link, with no clone) has none of.
const HISTORY: [&str; 3] = [REVIEW_HISTORY, SHOW_COMMIT, BLAME_LINES];

/// Room kept for a result's header and its note of where to read on.
pub(super) const FRAMING_CHARS: usize = 300;

/// The most drafts one turn writes, `propose_comment` and `reply_to_discussion`
/// together. A draft costs the user a look to accept or dismiss it, and what
/// the model is told by the code it reads is not the user's word, so a turn
/// with no end of drafts to write is stopped, not trusted.
pub(super) const DRAFTS_PER_TURN: usize = 50;

/// The argument a result that stopped carries to say where the next call
/// starts. The model never writes it: the call that reads on is the app's.
const OFFSET: &str = "offset";

pub(super) fn is_review_tool(name: &str) -> bool {
    NAMES.contains(&name) || name == CHANGE_REQUEST
}

/// The definition of `change_request`, which a review of a change request adds
/// to the nine every review has.
pub(super) fn change_request_definition() -> ToolDefinition {
    change_request::definition()
}

/// Whether the tool only reads, so it may run alongside the other calls of
/// its round. The two that draft run alone, in the order the model wrote them.
pub(super) fn only_reads(name: &str) -> bool {
    is_review_tool(name) && !matches!(name, PROPOSE_COMMENT | REPLY_TO_DISCUSSION)
}

/// Which side of a file a tool reads.
#[derive(Clone, Copy)]
pub(super) struct SideWord(pub(super) Side);

impl Vocabulary for SideWord {
    const WORDS: &'static [(&'static str, Self)] =
        &[("base", Self(Side::Base)), ("head", Self(Side::Head))];
}

/// What kind of comment a draft is.
#[derive(Clone, Copy)]
pub(super) struct KindWord(pub(super) CommentKind);

impl Vocabulary for KindWord {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("comment", Self(CommentKind::Comment)),
        ("question", Self(CommentKind::Question)),
        ("must_fix", Self(CommentKind::MustFix)),
        ("nit", Self(CommentKind::Nit)),
        ("praise", Self(CommentKind::Praise)),
    ];
}

/// Which discussions a listing keeps.
#[derive(Clone, Copy)]
pub(super) struct StateWord(pub(super) DiscussionState);

impl Vocabulary for StateWord {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("open", Self(DiscussionState::Open)),
        ("resolved", Self(DiscussionState::Resolved)),
    ];
}

/// How a diff treats whitespace.
#[derive(Clone, Copy)]
pub(super) struct WhitespaceWord(pub(super) Whitespace);

impl Vocabulary for WhitespaceWord {
    const WORDS: &'static [(&'static str, Self)] = &[
        ("exact", Self(Whitespace::Exact)),
        ("ignore_trailing", Self(Whitespace::IgnoreTrailing)),
        ("ignore_all", Self(Whitespace::IgnoreAll)),
    ];
}

/// What a tool read: the text, and the call that carries on when it stopped.
pub(super) struct Reply {
    pub(super) text: String,
    pub(super) read_on: Option<Resume>,
}

impl Reply {
    pub(super) fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            read_on: None,
        }
    }

    /// The text cut short, with the call that reads on: `tool` with these
    /// `arguments`.
    pub(super) fn cut(text: impl Into<String>, tool: &str, arguments: Value) -> Self {
        Self {
            text: text.into(),
            read_on: Some(Resume {
                tool: tool.to_owned(),
                arguments,
            }),
        }
    }
}

/// `arguments` with `key` set to `value`: the call that reads on from where
/// this one stopped.
pub(super) fn carry(arguments: &Value, key: &str, value: Value) -> Value {
    let mut carried = arguments.clone();
    match carried.as_object_mut() {
        Some(object) => {
            object.insert(key.to_owned(), value);
            carried
        }
        None => json!({ key: value }),
    }
}

/// `arguments` with the place the next call starts at.
pub(super) fn carry_offset(arguments: &Value, next: usize) -> Value {
    carry(arguments, OFFSET, json!(next))
}

/// Where a call that reads on starts: the offset it carries, or the start.
pub(super) fn offset_of(arguments: &Value) -> usize {
    arguments
        .get(OFFSET)
        .and_then(Value::as_u64)
        .and_then(|offset| usize::try_from(offset).ok())
        .unwrap_or(0)
}

/// What a row that alone is longer than the room ends with.
const ROW_CUT: &str = " […the rest of this row is not shown]";

/// The least a lone row may be cut down to: a result never has less room.
const ROW_FLOOR: usize = 200;

/// `rows` joined, as many as fit `budget` characters; how many that was.
pub(super) fn rows_within(rows: &[String], budget: usize) -> (String, usize) {
    let mut out = String::new();
    let mut shown = 0;
    for row in rows {
        // One row is always shown, or reading on would get nowhere. One that
        // is by itself more than the room is cut and says so, rather than be
        // sliced where the chat cuts a result.
        if shown > 0 && out.len() + row.len() + 1 > budget {
            break;
        }
        let room = budget.max(ROW_FLOOR);
        if shown == 0 && row.len() + 1 > room {
            out.push_str(within_bytes(row, room.saturating_sub(ROW_CUT.len() + 1)));
            out.push_str(ROW_CUT);
        } else {
            out.push_str(row);
        }
        out.push('\n');
        shown += 1;
    }
    (out, shown)
}

/// A refusal as the text the model reads.
pub(super) fn describe(error: &AppError) -> String {
    match error {
        AppError::InvalidInput(message)
        | AppError::NotFound(message)
        | AppError::InvalidState(message)
        | AppError::Conflict(message)
        | AppError::PermissionDenied(message) => message.clone(),
        other => other.to_string(),
    }
}

/// The date a commit was made, as the model reads dates.
pub(super) fn date_of(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis).map_or_else(
        || "an unknown date".to_owned(),
        |at| at.format("%Y-%m-%d").to_string(),
    )
}

pub(super) fn files_parameters() -> Parameters {
    Parameters::new()
        .optional_text(
            "status",
            "Only files with this kind of change: added, modified, deleted, renamed, copied, type_changed or submodule.",
        )
        .optional_text(
            "path",
            "Only files whose path contains this text, or matches this glob such as \"*.rs\" or \"src/**/test_*.py\".",
        )
}

pub(super) fn diff_parameters() -> Parameters {
    Parameters::new()
        .text(
            "path",
            "The file's path in the review, relative to the repository's root.",
        )
        .quantity(
            "start_line",
            "First line of the head version to read the changes of. Omit for the whole file.",
        )
        .quantity(
            "end_line",
            "Last line of the head version to read the changes of, inclusive.",
        )
        .optional_choice::<WhitespaceWord>(
            "whitespace",
            "How whitespace counts. Omit to ignore trailing whitespace and line endings.",
        )
}

pub(super) fn version_parameters() -> Parameters {
    Parameters::new()
        .text(
            "path",
            "The file's path in the review, relative to the repository's root.",
        )
        .choice::<SideWord>(
            "side",
            "base is the file before the change, head is the file after it.",
        )
        .quantity("start_line", "First line to read. Defaults to 1.")
        .quantity("end_line", "Last line to read, inclusive.")
}

pub(super) fn history_parameters() -> Parameters {
    Parameters::new()
        .optional_text(
            "path",
            "Only commits that touched this file, whenever they were made.",
        )
        .quantity("limit", "How many commits to list. Defaults to 20.")
}

pub(super) fn commit_parameters() -> Parameters {
    Parameters::new()
        .text(
            "commit",
            "The commit: its id or the start of it, as review_history lists it.",
        )
        .optional_text(
            "path",
            "A file to show the diff of in that commit. Omit for the list of files the commit changed.",
        )
}

pub(super) fn blame_parameters() -> Parameters {
    Parameters::new()
        .text(
            "path",
            "The file's path in the review, relative to the repository's root.",
        )
        .quantity("start_line", "First line to blame.")
        .quantity("end_line", "Last line to blame, inclusive.")
        .optional_choice::<SideWord>("side", "Which version's lines these are. Defaults to head.")
}

pub(super) fn discussions_parameters() -> Parameters {
    Parameters::new()
        .optional_text("path", "Only discussions in this file.")
        .optional_choice::<StateWord>("state", "Only open or only resolved discussions.")
}

pub(super) fn propose_parameters() -> Parameters {
    Parameters::new()
        .optional_text(
            "at",
            "The lines to comment on, as a version's bracketed name with lines, like [r2:11-12] \
             or [r2:11]. Give this, or path with start_line.",
        )
        .optional_text("path", "The file's path, when `at` is not given.")
        .optional_choice::<SideWord>(
            "side",
            "Which version the lines are of, when `at` is not given. Defaults to head.",
        )
        .quantity(
            "start_line",
            "First line to comment on, when `at` is not given.",
        )
        .quantity(
            "end_line",
            "Last line to comment on, inclusive. Defaults to start_line.",
        )
        .choice::<KindWord>(
            "kind",
            "must_fix for a defect that has to change, question for something you cannot tell, \
             nit for a small matter of taste, praise for something done well, comment otherwise.",
        )
        .text(
            "body",
            "The comment, in Markdown, written for the person reviewing. Quote code in backticks \
             only if the lines hold it.",
        )
        .optional_text(
            "suggestion",
            "The code that should replace the lines commented on, exactly as it should read.",
        )
}

pub(super) fn reply_parameters() -> Parameters {
    Parameters::new()
        .handle::<Discussion>(
            "discussion",
            "The discussion to reply in, by its bracketed name such as [k3].",
        )
        .text("body", "The reply, in Markdown.")
}

/// The definitions of the review's tools: all of them, or, for a review with
/// no repository, those that do not read its history.
pub(super) fn definitions(has_repository: bool) -> Vec<ToolDefinition> {
    let tool = |name: &str, description: &str, parameters: &Parameters| ToolDefinition {
        name: name.to_owned(),
        description: description.to_owned(),
        parameters: parameters.schema().as_json().clone(),
    };
    let all = vec![
        tool(
            REVIEW_FILES,
            "List the files the change under review touches, each with its kind of change, its \
             lines added and removed, whether the user viewed it, and its open discussions. Say \
             which kind of change or which path you want to narrow it.",
            &files_parameters(),
        ),
        tool(
            REVIEW_DIFF,
            "Read what changed in one file of the review as hunks with the line numbers of both \
             versions, and the bracketed names of the two versions to point at lines with. Read a \
             file's diff before you say what it does or comment on it.",
            &diff_parameters(),
        ),
        tool(
            READ_VERSION,
            "Read a file as it was before the change (base) or as it is after it (head), with line \
             numbers. Returns as many lines as this turn has room for; a read that stopped names \
             the point to read on from for read_more. Use it to see code around a change.",
            &version_parameters(),
        ),
        tool(
            REVIEW_HISTORY,
            "List the commits in the reviewed range, newest first: id, author, date and subject. \
             With a path, list the commits that touched that file instead.",
            &history_parameters(),
        ),
        tool(
            SHOW_COMMIT,
            "Show one commit: its message and the files it changed. With a path, show that file's \
             diff in the commit.",
            &commit_parameters(),
        ),
        tool(
            BLAME_LINES,
            "Say which commit last changed each stretch of lines of a file, and who made it. Lines \
             that are not committed yet say so.",
            &blame_parameters(),
        ),
        tool(
            LIST_DISCUSSIONS,
            "List the discussions of the review with their bracketed names, where they are, and \
             their comments.",
            &discussions_parameters(),
        ),
        tool(
            PROPOSE_COMMENT,
            "Draft a comment on lines of the change. It is a draft the user accepts or dismisses; \
             nothing is posted. Read the lines first: the comment is refused if they do not exist \
             or if it quotes code they do not hold. Use it when the user asks you to review the \
             change or to comment.",
            &propose_parameters(),
        ),
        tool(
            REPLY_TO_DISCUSSION,
            "Draft a reply in a discussion of the review. It is a draft the user accepts or \
             dismisses; nothing is posted.",
            &reply_parameters(),
        ),
    ];
    all.into_iter()
        .filter(|definition| has_repository || !HISTORY.contains(&definition.name.as_str()))
        .collect()
}

/// The step label shown while a call runs and kept on the turn record.
pub(super) fn activity_label(tool: &str, arguments: &Value) -> String {
    let path = arg_str(arguments, "path");
    let lines = || match (
        arg_u32(arguments, "start_line"),
        arg_u32(arguments, "end_line"),
    ) {
        (Some(start), Some(end)) if end > start => format!(" {start}–{end}"),
        (Some(start), _) => format!(" {start}"),
        _ => String::new(),
    };
    match tool {
        REVIEW_FILES => match arg_str(arguments, "path") {
            Some(path) => format!("Listed the changed files matching \"{path}\""),
            None => "Listed the changed files".to_owned(),
        },
        REVIEW_DIFF => format!("Read the diff of {}", path.unwrap_or("a file")),
        READ_VERSION => {
            let side = arg_str(arguments, "side").unwrap_or("head");
            format!("Read {} ({side}){}", path.unwrap_or("a file"), lines())
        }
        REVIEW_HISTORY => match path {
            Some(path) => format!("Read the history of {path}"),
            None => "Read the history of the change".to_owned(),
        },
        SHOW_COMMIT => {
            let commit = arg_str(arguments, "commit").unwrap_or("a commit");
            let short = commit.get(..7).unwrap_or(commit);
            match path {
                Some(path) => format!("Looked at {path} in commit {short}"),
                None => format!("Looked at commit {short}"),
            }
        }
        BLAME_LINES => format!("Blamed {}{}", path.unwrap_or("a file"), lines()),
        LIST_DISCUSSIONS => match path {
            Some(path) => format!("Listed the discussions in {path}"),
            None => "Listed the discussions".to_owned(),
        },
        PROPOSE_COMMENT => match arg_str(arguments, "at").or(path) {
            Some(place) => format!("Drafted a comment at {place}"),
            None => "Drafted a comment".to_owned(),
        },
        REPLY_TO_DISCUSSION => "Drafted a reply".to_owned(),
        CHANGE_REQUEST => "Read the pull request".to_owned(),
        other => format!("Running {other}"),
    }
}

impl ReviewTurn {
    /// The bracketed name of `side` of `path` in this turn's round.
    pub(super) fn version_name(&self, side: Side, path: &RepoPath) -> Result<String> {
        self.names
            .version(&ReviewNames::in_round(&self.snapshot.id, side, path))
    }

    /// Runs one review tool call. A refusal is the failed result the model
    /// reads and can act on, not an error that ends the turn; only names
    /// that cannot be kept, or a result that cannot be written, are errors.
    pub(super) async fn run_tool(
        &self,
        call: FunctionCall,
        max_chars: usize,
    ) -> Result<FunctionResult> {
        let room = max_chars.max(FRAMING_CHARS * 2);
        let arguments = &call.arguments;
        let outcome = match call.name.as_str() {
            REVIEW_FILES => self.review_files(arguments, room).await,
            REVIEW_DIFF => self.review_diff(arguments, room).await,
            READ_VERSION => self.read_version(arguments, room).await,
            REVIEW_HISTORY => self.review_history(arguments, room).await,
            SHOW_COMMIT => self.show_commit(arguments, room).await,
            BLAME_LINES => self.blame_lines(arguments, room).await,
            LIST_DISCUSSIONS => self.list_discussions(arguments, room).await,
            PROPOSE_COMMENT => self.propose_comment(arguments).await,
            REPLY_TO_DISCUSSION => self.reply_to_discussion(arguments).await,
            CHANGE_REQUEST => self.change_request(arguments, room).await,
            other => Err(AppError::InvalidInput(format!(
                "There is no review tool named {other}."
            ))),
        };
        self.names.keep().await?;
        Ok(match outcome {
            Ok(Reply { text, read_on }) => {
                FunctionResult::success(SourceResult::text(text, read_on).into_data()?)
            }
            Err(error) => FunctionResult::error("review_error", describe(&error)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_offered_once_and_only_two_of_them_write() {
        let definitions = definitions(true);
        let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, NAMES);
        let writers: Vec<&str> = NAMES
            .iter()
            .copied()
            .filter(|name| !only_reads(name))
            .collect();
        assert_eq!(writers, [PROPOSE_COMMENT, REPLY_TO_DISCUSSION]);
        assert!(!is_review_tool("read_file") && !only_reads("read_file"));
    }

    #[test]
    fn a_review_with_no_repository_is_not_offered_the_tools_that_read_history() {
        let offered: Vec<String> = definitions(false)
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        assert_eq!(offered.len(), NAMES.len() - HISTORY.len());
        for name in HISTORY {
            assert!(!offered.iter().any(|offered| offered == name), "{name}");
        }
        assert!(offered.iter().any(|offered| offered == READ_VERSION));
    }

    #[test]
    fn the_schemas_ask_for_what_a_call_cannot_do_without() {
        let required = |parameters: Parameters| -> Vec<String> {
            parameters.schema().as_json()["required"]
                .as_array()
                .map(|names| {
                    names
                        .iter()
                        .filter_map(|name| name.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        assert_eq!(required(diff_parameters()), ["path"]);
        assert_eq!(required(version_parameters()), ["path", "side"]);
        assert_eq!(required(commit_parameters()), ["commit"]);
        assert_eq!(required(propose_parameters()), ["kind", "body"]);
        assert_eq!(required(reply_parameters()), ["discussion", "body"]);
        assert!(required(files_parameters()).is_empty());
    }

    #[test]
    fn a_step_says_what_was_read() {
        assert_eq!(
            activity_label(REVIEW_DIFF, &json!({"path": "src/a.rs"})),
            "Read the diff of src/a.rs"
        );
        assert_eq!(
            activity_label(
                BLAME_LINES,
                &json!({"path": "src/a.rs", "start_line": 10, "end_line": 24})
            ),
            "Blamed src/a.rs 10–24"
        );
        assert_eq!(
            activity_label(
                READ_VERSION,
                &json!({"path": "src/a.rs", "side": "base", "start_line": 3})
            ),
            "Read src/a.rs (base) 3"
        );
        assert_eq!(
            activity_label(
                SHOW_COMMIT,
                &json!({"commit": "abcdef0123", "path": "a.rs"})
            ),
            "Looked at a.rs in commit abcdef0"
        );
        assert_eq!(
            activity_label(PROPOSE_COMMENT, &json!({"at": "[r2:11-12]"})),
            "Drafted a comment at [r2:11-12]"
        );
        assert_eq!(
            activity_label(REVIEW_FILES, &json!({})),
            "Listed the changed files"
        );
        assert_eq!(
            activity_label(LIST_DISCUSSIONS, &json!({"path": "src/a.rs"})),
            "Listed the discussions in src/a.rs"
        );
    }

    #[test]
    fn a_result_that_stops_carries_the_call_that_reads_on() {
        let arguments = json!({"path": "src/a.rs", "side": "head"});
        let reply = Reply::cut("rows", READ_VERSION, carry_offset(&arguments, 400));
        let resume = reply.read_on.unwrap();
        assert_eq!(resume.tool, READ_VERSION);
        assert_eq!(resume.arguments["offset"], 400);
        assert_eq!(resume.arguments["path"], "src/a.rs");
        assert_eq!(offset_of(&resume.arguments), 400);
        assert_eq!(offset_of(&arguments), 0);
    }

    #[test]
    fn rows_stop_where_the_room_ends_but_one_row_is_always_shown() {
        let rows: Vec<String> = (1..=5).map(|n| format!("row {n}")).collect();
        assert_eq!(
            rows_within(&rows, 100),
            ("row 1\nrow 2\nrow 3\nrow 4\nrow 5\n".to_owned(), 5)
        );
        assert_eq!(rows_within(&rows, 14), ("row 1\nrow 2\n".to_owned(), 2));
        assert_eq!(rows_within(&rows, 1), ("row 1\n".to_owned(), 1));
    }

    #[test]
    fn a_row_that_alone_is_more_than_the_room_is_cut_and_says_so() {
        let rows = vec!["x".repeat(5_000), "next".to_owned()];
        let (text, shown) = rows_within(&rows, 600);
        assert_eq!(shown, 1);
        assert!(text.len() <= 601, "{}", text.len());
        assert!(
            text.ends_with("[…the rest of this row is not shown]\n"),
            "{text}"
        );
    }
}
