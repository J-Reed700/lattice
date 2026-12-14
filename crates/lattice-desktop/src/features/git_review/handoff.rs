//! Handing a review to an agent (design §10.8, §10.9).
//!
//! "Send to chat" composes the comments the user has written or accepted into
//! one message and puts it in the composer, where the user sees it before it
//! goes; the page marks the comments sent once the message is. "Copy as
//! Markdown" is the same text with a title and the comparison, for pasting
//! into any other agent. The text is made by one function, so the composer and
//! the export never format separately.
//!
//! Locations are plain `path:lines (side)` rather than the bracketed names a
//! chat uses to point at lines, because the reader may be another agent that
//! has none.
//!
//! "Review with AI" composes the other message: the one that asks this chat's
//! model to read the changes and draft comments.

use super::errors::review_not_found;
use super::lens_prompts;
use super::notes::{fenced, one_line, NAME_CHARS};
use super::prompt::{file_line, hidden_counts, hidden_text};
use super::repository::{self, ReviewSummary};
use super::service::GitReviewService;
use lattice_core::application::contracts::git_review::{
    AnchorStatusDto, AuthorDto, CommentDto, CommentStatusDto, DiscussionDto, DiscussionStateDto,
    HandoffDto, HandoffScopeDto, SideDto,
};
use lattice_core::domain::git_review::comparison::default_title;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{classify_paths, CommentId, CommentKind, ReviewId};
use lattice_core::shared::{AppError, Result};
use std::collections::BTreeSet;
use std::path::Path;

/// The most lines of the anchored code a comment quotes.
const QUOTED_LINES: usize = 12;

/// The most files "Review with AI" names before it counts the rest.
const AI_PASS_FILES: usize = 200;

/// Which comments a handoff carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffScope {
    /// The comments no handoff has carried yet.
    Unsent,
    /// Every comment the user wrote or accepted.
    All,
    /// These comments.
    Comments(Vec<CommentId>),
}

impl TryFrom<HandoffScopeDto> for HandoffScope {
    type Error = AppError;

    fn try_from(dto: HandoffScopeDto) -> Result<Self> {
        Ok(match dto {
            HandoffScopeDto::Unsent => Self::Unsent,
            HandoffScopeDto::All => Self::All,
            HandoffScopeDto::Comments(ids) => Self::Comments(
                ids.iter()
                    .map(|id| CommentId::parse(id))
                    .collect::<std::result::Result<_, _>>()?,
            ),
        })
    }
}

/// How the same comments are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// A message to put in a chat.
    Message,
    /// A document: a title and the comparison first.
    Document,
}

impl GitReviewService {
    /// The message "Send to chat" puts in the composer, and the comments it
    /// carries.
    pub async fn compose_handoff(
        &self,
        review: &ReviewId,
        scope: &HandoffScope,
    ) -> Result<HandoffDto> {
        let (text, comment_ids) = self.build_handoff(review, scope, Style::Message).await?;
        Ok(HandoffDto { text, comment_ids })
    }

    /// The same comments as a Markdown document, for pasting elsewhere.
    pub async fn export_markdown(&self, review: &ReviewId, scope: &HandoffScope) -> Result<String> {
        Ok(self.build_handoff(review, scope, Style::Document).await?.0)
    }

    async fn build_handoff(
        &self,
        review: &ReviewId,
        scope: &HandoffScope,
        style: Style,
    ) -> Result<(String, Vec<String>)> {
        let summary = repository::review_summary(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let discussions = self.discussions(review, None).await?;
        let entries = select(&discussions, scope)?;
        if entries.is_empty() {
            return Err(AppError::InvalidInput(
                match scope {
                    HandoffScope::Unsent => "There are no unsent comments.",
                    HandoffScope::All | HandoffScope::Comments(_) => {
                        "This review has no comments of yours yet."
                    }
                }
                .to_owned(),
            ));
        }
        let ids = entries
            .iter()
            .flat_map(|entry| entry.comments.iter().map(|comment| comment.id.clone()))
            .collect();
        let text = render(&facts(&summary), &entries, style);
        Ok((text, ids))
    }

    /// Records that the comments went to a chat, so the next "Send to chat"
    /// leaves them out. A draft cannot be sent: the handoff is the user's
    /// record, and a draft is not in it until it is accepted. The discussion
    /// aggregate says so (`Discussion::mark_sent`); the repository reads the
    /// discussions and writes the marks in one unit of work, so what the rule
    /// was applied to is what is written.
    pub async fn mark_sent(&self, comments: &[CommentId]) -> Result<()> {
        if comments.is_empty() {
            return Ok(());
        }
        repository::mark_sent(&self.database, comments, self.now()).await
    }

    /// The message "Review with AI" sends in the review's chat: the files the
    /// filter shows, the kinds of comment, and what to do with them.
    pub async fn compose_ai_pass(&self, review: &ReviewId, filter: &Filter) -> Result<String> {
        let summary = repository::review_summary(&self.database, review)
            .await?
            .ok_or_else(review_not_found)?;
        let list = self.files(review, &summary.snapshot.id, filter).await?;
        if list.files.is_empty() {
            return Err(AppError::InvalidInput(
                "The filter shows no files, so there is nothing to review. Widen it and try again."
                    .to_owned(),
            ));
        }
        let rows: Vec<String> = list
            .files
            .iter()
            .take(AI_PASS_FILES)
            .map(|file| format!("- {}", file_line(file)))
            .collect();
        let mut files = rows.join("\n");
        if list.files.len() > AI_PASS_FILES {
            files.push_str(&format!(
                "\n- and {} more (review_files lists them)",
                list.files.len() - AI_PASS_FILES
            ));
        }
        let left_out = hidden_text(&hidden_counts(&list.hidden_by))
            .map(|hidden| format!("The filter leaves out {hidden}.\n\n"))
            .unwrap_or_default();
        let content_kind = classify_paths(list.files.iter().map(|file| file.path.as_str()));
        let lens_section = lens_prompts::chat_lens_note(
            &summary.review.lens,
            content_kind,
            summary.review.comparison.is_git(),
            summary.review.comparison.is_single_document(),
            lens_prompts::MAX_PASS_RUBRIC_CHARS,
        )
        .map(|note| format!("{note}\n\n"))
        .unwrap_or_default();
        let kinds: Vec<&str> = CommentKind::ALL.iter().map(|kind| kind.as_str()).collect();
        let which = if list.files.len() == 1 {
            "this file".to_owned()
        } else {
            format!("these {} files", list.files.len())
        };
        Ok(format!(
            "Please review the change in this review (\"{}\", round {}). Go through {which}:\n\n\
             {files}\n\n\
             {left_out}\
             {lens_section}\
             Read each file's diff with review_diff, and use read_version when you need the code \
             around it. Then draft comments with propose_comment: one for each thing that needs \
             the author's attention, anchored to the exact lines it is about. The kinds are {}: \
             use must_fix for a defect or a risk that has to change, question for something you \
             cannot tell from the code, nit for a small matter of taste, praise for something done \
             well, and comment for anything else. Leave code that is fine without a comment. \
             When you have been through the files, finish with a short summary of what you found, \
             most important first.",
            one_line(&summary.review.title, NAME_CHARS),
            summary.snapshot.sequence,
            kinds.join(", "),
        ))
    }
}

/// One discussion with the comments of it that a handoff carries.
struct Entry<'a> {
    discussion: &'a DiscussionDto,
    comments: Vec<&'a CommentDto>,
}

/// The discussions with their in-scope comments, in the order a reader takes
/// them: files in path order, and within one file the most important kind
/// first (must fix, then questions, comments, nits, praise), then by line.
fn select<'a>(discussions: &'a [DiscussionDto], scope: &HandoffScope) -> Result<Vec<Entry<'a>>> {
    let named: BTreeSet<&str> = match scope {
        HandoffScope::Comments(ids) => ids.iter().map(CommentId::as_str).collect(),
        HandoffScope::Unsent | HandoffScope::All => BTreeSet::new(),
    };
    let mut found: BTreeSet<&str> = BTreeSet::new();
    let mut entries: Vec<Entry<'a>> = Vec::new();
    for discussion in discussions {
        let comments: Vec<&CommentDto> = discussion
            .comments
            .iter()
            .filter(|comment| match scope {
                HandoffScope::Unsent => {
                    comment.status == CommentStatusDto::Posted
                        && comment.author != AuthorDto::Forge
                        && comment.sent_at.is_none()
                }
                HandoffScope::All => comment.status == CommentStatusDto::Posted,
                HandoffScope::Comments(_) => named.contains(comment.id.as_str()),
            })
            .collect();
        for comment in &comments {
            found.insert(comment.id.as_str());
        }
        if !comments.is_empty() {
            entries.push(Entry {
                discussion,
                comments,
            });
        }
    }
    if named.iter().any(|id| !found.contains(id)) {
        return Err(AppError::NotFound(
            "A comment you chose no longer exists.".to_owned(),
        ));
    }
    if entries
        .iter()
        .flat_map(|entry| &entry.comments)
        .any(|comment| comment.status == CommentStatusDto::Draft)
    {
        return Err(AppError::InvalidInput(
            "A draft can't be sent. Accept it first, or leave it out.".to_owned(),
        ));
    }
    entries.sort_by_key(|entry| {
        (
            entry.discussion.anchor.path.clone(),
            entry
                .comments
                .iter()
                .map(|comment| CommentKind::from(comment.kind).handoff_rank())
                .min()
                .unwrap_or(u8::MAX),
            entry.discussion.anchor.start_line,
        )
    });
    Ok(entries)
}

/// What the text says about the review it comes from.
struct ReviewFacts {
    title: String,
    repository: String,
    comparison: String,
    round: u32,
}

fn facts(summary: &ReviewSummary) -> ReviewFacts {
    // What the review, its folder and its comparison are called was chosen
    // by whoever made them, and goes into a heading: one line each.
    ReviewFacts {
        title: one_line(&summary.review.title, NAME_CHARS),
        repository: Path::new(summary.review.root.as_deref().unwrap_or_default())
            .file_name()
            .map_or_else(
                || "the repository".to_owned(),
                |name| one_line(&name.to_string_lossy(), NAME_CHARS),
            ),
        comparison: one_line(&default_title(&summary.review.comparison, None), NAME_CHARS),
        round: summary.snapshot.sequence,
    }
}

/// The comments as text: a heading for the message or the document, then each
/// file's discussions.
fn render(review: &ReviewFacts, entries: &[Entry<'_>], style: Style) -> String {
    let count: usize = entries.iter().map(|entry| entry.comments.len()).sum();
    let files: BTreeSet<&str> = entries
        .iter()
        .map(|entry| entry.discussion.anchor.path.as_str())
        .collect();
    let comments = if count == 1 { "comment" } else { "comments" };
    let noun = if files.len() == 1 { "file" } else { "files" };
    let mut out = match style {
        Style::Message => format!(
            "Review comments on \"{}\" in {}, round {}: {count} {comments} in {} {noun}. Within a \
             file the most important come first. Each gives its place as `path:lines (side)`: the \
             head side is the code after the change, the base side the code before it.\n",
            review.title,
            review.repository,
            review.round,
            files.len(),
        ),
        Style::Document => format!(
            "# Review: {}\n\n{} · {} · round {} · {count} {comments} in {} {noun}\n\n\
             Each comment gives its place as `path:lines (side)`: the head side is the code after \
             the change, the base side the code before it.\n",
            review.title,
            review.repository,
            review.comparison,
            review.round,
            files.len(),
        ),
    };
    let mut path = "";
    for entry in entries {
        let discussion = entry.discussion;
        if discussion.anchor.path != path {
            path = &discussion.anchor.path;
            out.push_str(&format!("\n## {}\n", one_line(path, NAME_CHARS)));
        }
        out.push('\n');
        out.push_str(&entry_text(entry));
    }
    out
}

fn entry_text(entry: &Entry<'_>) -> String {
    let discussion = entry.discussion;
    let anchor = &discussion.anchor;
    let first = anchor.start_line;
    let last = first
        .saturating_add(anchor.line_count.max(1))
        .saturating_sub(1);
    // The place sits in a code span in a heading: a path with a line break or
    // a backtick must not end either.
    let path = one_line(&anchor.path, NAME_CHARS);
    let place = if last > first {
        format!("{path}:{first}-{last}")
    } else {
        format!("{path}:{first}")
    };
    let side = match anchor.side {
        SideDto::Base => "base",
        SideDto::Head => "head",
    };
    let top = entry
        .comments
        .iter()
        .map(|comment| CommentKind::from(comment.kind))
        .min_by_key(|kind| kind.handoff_rank())
        .map_or("", CommentKind::label);
    let mut flags = String::new();
    if discussion.state == DiscussionStateDto::Resolved {
        flags.push_str(" · resolved");
    }
    match discussion.anchor_status {
        AnchorStatusDto::Outdated => {
            flags.push_str(" · outdated: the code changed since; these lines are as they were");
        }
        AnchorStatusDto::FileGone => flags.push_str(" · its file is no longer in the review"),
        AnchorStatusDto::Current | AnchorStatusDto::Moved => {}
    }
    let mut out = format!("### `{place}` ({side}) · {top}{flags}\n");
    let quoted: Vec<&str> = discussion.quoted.iter().map(String::as_str).collect();
    for line in quoted.iter().take(QUOTED_LINES) {
        out.push_str(if line.is_empty() { ">" } else { "> " });
        out.push_str(line);
        out.push('\n');
    }
    if quoted.len() > QUOTED_LINES {
        out.push_str(&format!(
            "> … ({} more lines)\n",
            quoted.len() - QUOTED_LINES
        ));
    }
    for comment in &entry.comments {
        out.push('\n');
        out.push_str(&format!(
            "**{} · {}:** {}\n",
            author(comment),
            CommentKind::from(comment.kind).label(),
            comment.body.trim()
        ));
        if let Some(suggestion) = &comment.suggestion {
            out.push_str("\nSuggested replacement for these lines:\n");
            out.push_str(&fenced(suggestion, "text"));
            out.push('\n');
        }
    }
    out
}

fn author(comment: &CommentDto) -> &'static str {
    match comment.author {
        AuthorDto::User => "Reviewer",
        AuthorDto::Assistant => "Reviewer (drafted by the assistant)",
        AuthorDto::Forge => "Code host",
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
