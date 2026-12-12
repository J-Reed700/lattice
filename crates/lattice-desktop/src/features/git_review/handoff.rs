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

use super::binding_repository;
use super::errors::review_not_found;
use super::notes::fenced;
use super::prompt::{file_line, hidden_counts, hidden_text};
use super::repository::{self, ReviewSummary};
use super::service::GitReviewService;
use lattice_core::application::contracts::git_review::{
    AnchorStatusDto, AuthorDto, CommentDto, CommentStatusDto, DiscussionDto, DiscussionStateDto,
    HandoffDto, HandoffScopeDto, SideDto,
};
use lattice_core::domain::git_review::comparison::default_title;
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::{CommentId, CommentKind, ReviewId};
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
        let (text, comment_ids) = self.handoff(review, scope, Style::Message).await?;
        Ok(HandoffDto { text, comment_ids })
    }

    /// The same comments as a Markdown document, for pasting elsewhere.
    pub async fn export_markdown(&self, review: &ReviewId, scope: &HandoffScope) -> Result<String> {
        Ok(self.handoff(review, scope, Style::Document).await?.0)
    }

    async fn handoff(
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
    /// aggregate says so (`Discussion::mark_sent`); the write is the
    /// repository's, in one unit of work.
    pub async fn mark_sent(&self, comments: &[CommentId]) -> Result<()> {
        if comments.is_empty() {
            return Ok(());
        }
        let owners = binding_repository::comment_reviews(&self.database, comments).await?;
        if comments
            .iter()
            .any(|id| !owners.iter().any(|(comment, _)| comment == id))
        {
            return Err(AppError::NotFound(
                "A comment you sent no longer exists.".to_owned(),
            ));
        }
        let at = self.now();
        let reviews: BTreeSet<&ReviewId> = owners.iter().map(|(_, review)| review).collect();
        for review in reviews {
            let mut discussions =
                repository::list_discussions(&self.database, review, None).await?;
            for discussion in &mut discussions {
                let held: Vec<CommentId> = comments
                    .iter()
                    .filter(|id| discussion.comment(id).is_some())
                    .cloned()
                    .collect();
                if !held.is_empty() {
                    discussion.mark_sent(&held, at)?;
                }
            }
        }
        let mut tx = self.database.begin_write().await?;
        let marked = repository::mark_sent_in(&mut tx, comments, at).await?;
        if usize::try_from(marked).ok() != Some(comments.len()) {
            return Err(AppError::Conflict(
                "Some of those comments changed while they were being marked as sent. Try again."
                    .to_owned(),
            ));
        }
        tx.commit().await?;
        Ok(())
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
             Read each file's diff with review_diff, and use read_version when you need the code \
             around it. Then draft comments with propose_comment: one for each thing that needs \
             the author's attention, anchored to the exact lines it is about. The kinds are {}: \
             use must_fix for a defect or a risk that has to change, question for something you \
             cannot tell from the code, nit for a small matter of taste, praise for something done \
             well, and comment for anything else. Leave code that is fine without a comment. \
             When you have been through the files, finish with a short summary of what you found, \
             most important first.",
            summary.review.title,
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
    ReviewFacts {
        title: summary.review.title.clone(),
        repository: Path::new(summary.review.root.as_deref().unwrap_or_default())
            .file_name()
            .map_or_else(
                || "the repository".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            ),
        comparison: default_title(&summary.review.comparison, None),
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
            out.push_str(&format!("\n## {path}\n"));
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
    let place = if last > first {
        format!("{}:{first}-{last}", anchor.path)
    } else {
        format!("{}:{first}", anchor.path)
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
mod tests {
    use super::*;
    use lattice_core::application::contracts::git_review::{
        AnchorDto, CommentKindDto, OriginDto, PublishStateDto,
    };

    fn comment(id: &str, kind: CommentKindDto, body: &str) -> CommentDto {
        CommentDto {
            id: id.to_owned(),
            author: AuthorDto::User,
            kind,
            body: body.to_owned(),
            suggestion: None,
            status: CommentStatusDto::Posted,
            conversation_id: None,
            sent_at: None,
            created_at: 1,
            edited_at: None,
            forge_author: None,
            forge_url: None,
            publish_state: PublishStateDto::Local,
            publish_error: None,
        }
    }

    fn discussion(
        id: &str,
        path: &str,
        line: u32,
        count: u32,
        comments: Vec<CommentDto>,
    ) -> DiscussionDto {
        DiscussionDto {
            id: id.to_owned(),
            anchor: AnchorDto {
                snapshot_id: "s1".to_owned(),
                side: SideDto::Head,
                path: path.to_owned(),
                start_line: line,
                line_count: count,
            },
            anchor_status: AnchorStatusDto::Current,
            quoted: (0..count).map(|n| format!("line {}", line + n)).collect(),
            state: DiscussionStateDto::Open,
            comments,
            created_at: 1,
            updated_at: 1,
            origin: OriginDto::Local,
            forge_url: None,
        }
    }

    fn ids(entries: &[Entry<'_>]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| entry.discussion.id.clone())
            .collect()
    }

    #[test]
    fn files_come_in_path_order_and_the_most_important_kind_first_within_one() {
        let found = vec![
            discussion(
                "z-nit",
                "b.rs",
                1,
                1,
                vec![comment("c1", CommentKindDto::Nit, "n")],
            ),
            discussion(
                "late-fix",
                "a.rs",
                40,
                1,
                vec![comment("c2", CommentKindDto::MustFix, "f")],
            ),
            discussion(
                "early-nit",
                "a.rs",
                2,
                1,
                vec![comment("c3", CommentKindDto::Nit, "n")],
            ),
            discussion(
                "early-fix",
                "a.rs",
                5,
                1,
                vec![comment("c4", CommentKindDto::MustFix, "f")],
            ),
            discussion(
                "question",
                "a.rs",
                1,
                1,
                vec![comment("c5", CommentKindDto::Question, "q")],
            ),
            discussion(
                "praise",
                "a.rs",
                3,
                1,
                vec![comment("c6", CommentKindDto::Praise, "p")],
            ),
        ];

        let entries = select(&found, &HandoffScope::All).unwrap();

        assert_eq!(
            ids(&entries),
            [
                "early-fix",
                "late-fix",
                "question",
                "early-nit",
                "praise",
                "z-nit"
            ]
        );
    }

    #[test]
    fn a_discussion_ranks_by_its_most_important_comment_in_scope() {
        let mut quiet = comment("c2", CommentKindDto::Comment, "ok");
        quiet.sent_at = Some(5);
        let found = vec![discussion(
            "thread",
            "a.rs",
            1,
            1,
            vec![comment("c1", CommentKindDto::Nit, "nit"), quiet],
        )];

        let unsent = select(&found, &HandoffScope::Unsent).unwrap();
        assert_eq!(
            unsent[0].comments.len(),
            1,
            "only the unsent comment is carried"
        );
        assert_eq!(unsent[0].comments[0].id, "c1");
        let all = select(&found, &HandoffScope::All).unwrap();
        assert_eq!(all[0].comments.len(), 2);
    }

    #[test]
    fn what_a_draft_or_the_code_host_wrote_is_not_the_users_to_send() {
        let mut draft = comment("draft", CommentKindDto::Comment, "maybe");
        draft.author = AuthorDto::Assistant;
        draft.status = CommentStatusDto::Draft;
        let mut forge = comment("forge", CommentKindDto::Comment, "from the host");
        forge.author = AuthorDto::Forge;
        let found = vec![discussion(
            "thread",
            "a.rs",
            1,
            1,
            vec![comment("mine", CommentKindDto::Nit, "n"), draft, forge],
        )];

        let unsent = select(&found, &HandoffScope::Unsent).unwrap();
        let carried: Vec<&str> = unsent[0].comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(carried, ["mine"]);

        let named = HandoffScope::Comments(vec![CommentId::parse("draft").unwrap()]);
        let refused = select(&found, &named).err().expect("a draft is refused");
        assert!(refused.to_string().contains("Accept it first"), "{refused}");
        let gone = HandoffScope::Comments(vec![CommentId::parse("nobody").unwrap()]);
        assert!(matches!(select(&found, &gone), Err(AppError::NotFound(_))));
    }

    fn facts() -> ReviewFacts {
        ReviewFacts {
            title: "Add the strip".to_owned(),
            repository: "lattice".to_owned(),
            comparison: "feat against main".to_owned(),
            round: 2,
        }
    }

    #[test]
    fn an_entry_says_where_it_is_what_it_quotes_and_what_state_it_is_in() {
        let mut found = discussion(
            "d1",
            "src/a.rs",
            11,
            14,
            vec![comment("c1", CommentKindDto::Question, "Why?")],
        );
        found.state = DiscussionStateDto::Resolved;
        found.anchor_status = AnchorStatusDto::Outdated;
        found.quoted[1] = String::new();
        let entries = vec![Entry {
            comments: found.comments.iter().collect(),
            discussion: &found,
        }];

        let text = render(&facts(), &entries, Style::Message);

        let heading = "### `src/a.rs:11-24` (head) · Question · resolved · outdated: the code \
                       changed since; these lines are as they were";
        assert!(text.contains(heading), "{text}");
        assert!(
            text.contains("\n> line 11\n>\n> line 13\n"),
            "an empty line is quoted bare"
        );
        assert!(
            text.contains("> line 22\n> … (2 more lines)\n\n**Reviewer · Question:** Why?\n"),
            "a long quote stops and says so: {text}"
        );
    }

    #[test]
    fn a_suggestion_with_backticks_gets_a_fence_it_cannot_close() {
        let mut with_code = comment("c1", CommentKindDto::MustFix, "Use a block");
        with_code.suggestion = Some("```\nx\n```".to_owned());
        let found = discussion("d1", "a.rs", 1, 1, vec![with_code]);
        let entries = vec![Entry {
            comments: found.comments.iter().collect(),
            discussion: &found,
        }];

        let text = render(&facts(), &entries, Style::Message);

        assert!(
            text.contains("Suggested replacement for these lines:\n````text\n```\nx\n```\n````\n"),
            "{text}"
        );
    }

    #[test]
    fn the_export_has_a_title_and_the_comparison_and_the_message_has_neither() {
        let found = discussion(
            "d1",
            "a.rs",
            1,
            1,
            vec![comment("c1", CommentKindDto::Nit, "n")],
        );
        let entries = vec![Entry {
            comments: found.comments.iter().collect(),
            discussion: &found,
        }];

        let message = render(&facts(), &entries, Style::Message);
        assert!(message.starts_with(
            "Review comments on \"Add the strip\" in lattice, round 2: 1 comment in 1 file."
        ));
        assert!(!message.contains("feat against main"));

        let document = render(&facts(), &entries, Style::Document);
        assert!(document.starts_with(
            "# Review: Add the strip\n\nlattice · feat against main · round 2 · 1 comment in 1 file\n"
        ));
        assert!(document.ends_with(&message[message.find("\n## a.rs").unwrap()..]));
    }

    #[test]
    fn a_scope_is_read_from_the_page_and_a_bad_id_is_refused() {
        assert_eq!(
            HandoffScope::try_from(HandoffScopeDto::Unsent).unwrap(),
            HandoffScope::Unsent
        );
        assert_eq!(
            HandoffScope::try_from(HandoffScopeDto::Comments(vec!["c1".to_owned()])).unwrap(),
            HandoffScope::Comments(vec![CommentId::parse("c1").unwrap()])
        );
        assert!(HandoffScope::try_from(HandoffScopeDto::Comments(vec!["a/b".to_owned()])).is_err());
    }
}
