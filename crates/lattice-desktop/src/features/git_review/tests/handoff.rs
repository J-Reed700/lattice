//! Handing comments to an agent: the scopes, what the message says, sent
//! marking, the Markdown export and the message "Review with AI" sends.

use super::support::{ids, Harness};
use super::turn::{feature_review, CHAT};
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::handoff::HandoffScope;
use lattice_core::application::contracts::git_review::{AnchorDto, GitReviewDto, SideDto};
use lattice_core::domain::git_review::filter::{Filter, GlobPattern};
use lattice_core::domain::git_review::{
    CommentBody, CommentId, CommentKind, DiscussionId, ReviewId, Suggestion,
};
use lattice_core::shared::AppError;
use std::path::Path;

fn anchor(review: &GitReviewDto, path: &str, line: u32, count: u32) -> AnchorDto {
    AnchorDto {
        snapshot_id: review.snapshot.id.clone(),
        side: SideDto::Head,
        path: path.to_owned(),
        start_line: line,
        line_count: count,
    }
}

struct Comments {
    review: ReviewId,
    /// The must-fix on `a.rs` lines 2–3, the nit on its line 1, the question on `c.md`.
    fix: String,
    nit: String,
    question: String,
    /// The assistant's draft on `c.md`.
    draft: String,
}

/// One discussion on `path`, opened by `writer`; the id of its first comment.
async fn discuss(
    h: &Harness,
    review: &GitReviewDto,
    place: (&str, u32, u32),
    kind: CommentKind,
    body: &str,
    suggestion: Option<&str>,
    writer: Writer,
) -> String {
    let (review_id, _) = ids(review);
    let made = h
        .service
        .add_discussion(
            &review_id,
            anchor(review, place.0, place.1, place.2),
            kind,
            CommentBody::parse(body).unwrap(),
            suggestion.map(|text| Suggestion::parse(text).unwrap()),
            writer,
        )
        .await
        .unwrap();
    made.comments[0].id.clone()
}

/// Three comments by the user and a draft by the assistant.
async fn commented() -> (Harness, GitReviewDto, Comments) {
    let (h, review) = feature_review().await;
    // The chat the assistant's draft comes from: a comment names a conversation that exists.
    sqlx::query("INSERT INTO conversations (id, title) VALUES (?, 'The review chat')")
        .bind(CHAT)
        .execute(&h.pool)
        .await
        .unwrap();
    let (review_id, _) = ids(&review);
    let fix = discuss(
        &h,
        &review,
        ("a.rs", 2, 2),
        CommentKind::MustFix,
        "Fix `a`.",
        Some("let a = 3;"),
        Writer::User,
    )
    .await;
    let nit = discuss(
        &h,
        &review,
        ("a.rs", 1, 1),
        CommentKind::Nit,
        "Rename `x`",
        None,
        Writer::User,
    )
    .await;
    let question = discuss(
        &h,
        &review,
        ("c.md", 1, 1),
        CommentKind::Question,
        "Why a title?",
        None,
        Writer::User,
    )
    .await;
    let draft = discuss(
        &h,
        &review,
        ("c.md", 1, 1),
        CommentKind::Comment,
        "Maybe retitle",
        None,
        Writer::Assistant {
            conversation_id: CHAT.to_owned(),
            message_id: None,
        },
    )
    .await;
    (
        h,
        review,
        Comments {
            review: review_id,
            fix,
            nit,
            question,
            draft,
        },
    )
}

/// How many comments no handoff has carried.
async fn unsent(h: &Harness, review: &ReviewId) -> u32 {
    h.service.get(review).await.unwrap().unsent_comments
}

fn repository_of(h: &Harness) -> String {
    Path::new(&h.root)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn comment_ids(texts: &[&String]) -> Vec<CommentId> {
    texts
        .iter()
        .map(|id| CommentId::parse(id).unwrap())
        .collect()
}

#[tokio::test]
async fn the_handoff_groups_by_file_puts_the_must_fix_first_and_carries_what_it_names() {
    let (h, review, comments) = commented().await;

    let handoff = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::Unsent)
        .await
        .unwrap();

    let expected = format!(
        "Review comments on \"{title}\" in {repo}, round 1: 3 comments in 2 files. Within a file \
         the most important come first. Each gives its place as `path:lines (side)`: the head \
         side is the code after the change, the base side the code before it.\n\
         \n\
         ## a.rs\n\
         \n\
         ### `a.rs:2-3` (head) · Must fix\n\
         >     let a = 2;\n\
         >     log(a);\n\
         \n\
         **Reviewer · Must fix:** Fix `a`.\n\
         \n\
         Suggested replacement for these lines:\n\
         ```text\n\
         let a = 3;\n\
         ```\n\
         \n\
         ### `a.rs:1` (head) · Nit\n\
         > fn x() {{\n\
         \n\
         **Reviewer · Nit:** Rename `x`\n\
         \n\
         ## c.md\n\
         \n\
         ### `c.md:1` (head) · Question\n\
         > # Title\n\
         \n\
         **Reviewer · Question:** Why a title?\n",
        title = review.title,
        repo = repository_of(&h),
    );
    assert_eq!(handoff.text, expected);
    assert_eq!(
        handoff.comment_ids,
        [
            comments.fix.clone(),
            comments.nit.clone(),
            comments.question.clone()
        ],
        "in the order the text gives them"
    );
}

#[tokio::test]
async fn a_draft_is_in_no_handoff_until_it_is_accepted() {
    let (h, _review, comments) = commented().await;

    for scope in [HandoffScope::Unsent, HandoffScope::All] {
        let handoff = h
            .service
            .compose_handoff(&comments.review, &scope)
            .await
            .unwrap();
        assert!(!handoff.text.contains("Maybe retitle"));
        assert!(!handoff.comment_ids.contains(&comments.draft));
    }

    let named = HandoffScope::Comments(comment_ids(&[&comments.draft]));
    let refusal = h
        .service
        .compose_handoff(&comments.review, &named)
        .await
        .unwrap_err();
    assert!(refusal.to_string().contains("Accept it first"), "{refusal}");

    h.service
        .accept_drafts(&comment_ids(&[&comments.draft]))
        .await
        .unwrap();
    let handoff = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::Unsent)
        .await
        .unwrap();
    assert!(handoff
        .text
        .contains("**Reviewer (drafted by the assistant) · Comment:** Maybe retitle"));
    assert_eq!(handoff.comment_ids.len(), 4);
}

#[tokio::test]
async fn sending_marks_comments_and_the_next_handoff_leaves_them_out() {
    let (h, _review, comments) = commented().await;
    let sent = comment_ids(&[&comments.fix, &comments.nit]);
    assert_eq!(unsent(&h, &comments.review).await, 3);

    h.service.mark_sent(&sent).await.unwrap();

    assert_eq!(unsent(&h, &comments.review).await, 1);
    let next = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::Unsent)
        .await
        .unwrap();
    assert_eq!(next.comment_ids, std::slice::from_ref(&comments.question));
    assert!(next.text.contains("1 comment in 1 file") && !next.text.contains("Fix `a`"));

    // `All` still carries what was sent, and says nothing of it being sent.
    let all = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::All)
        .await
        .unwrap();
    assert_eq!(all.comment_ids.len(), 3);

    // Nothing is left to send.
    h.service
        .mark_sent(&comment_ids(&[&comments.question]))
        .await
        .unwrap();
    let none = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::Unsent)
        .await
        .unwrap_err();
    assert!(
        matches!(&none, AppError::InvalidInput(message) if message == "There are no unsent comments."),
        "{none}"
    );
}

#[tokio::test]
async fn a_draft_cannot_be_marked_sent_and_a_missing_comment_is_not_found() {
    let (h, _review, comments) = commented().await;

    let draft = h
        .service
        .mark_sent(&comment_ids(&[&comments.fix, &comments.draft]))
        .await
        .unwrap_err();
    assert!(
        draft.to_string().contains("can't go from draft to sent"),
        "{draft}"
    );
    let discussions = h.service.discussions(&comments.review, None).await.unwrap();
    assert!(
        discussions
            .iter()
            .flat_map(|d| &d.comments)
            .all(|comment| comment.sent_at.is_none()),
        "a refused mark marks nothing"
    );

    let gone = h
        .service
        .mark_sent(&[CommentId::parse("no-such-comment").unwrap()])
        .await
        .unwrap_err();
    assert!(matches!(gone, AppError::NotFound(_)), "{gone}");
    h.service.mark_sent(&[]).await.unwrap();
}

#[tokio::test]
async fn named_comments_are_the_only_ones_carried() {
    let (h, _review, comments) = commented().await;

    let handoff = h
        .service
        .compose_handoff(
            &comments.review,
            &HandoffScope::Comments(comment_ids(&[&comments.nit])),
        )
        .await
        .unwrap();

    assert_eq!(handoff.comment_ids, std::slice::from_ref(&comments.nit));
    assert!(handoff.text.contains("1 comment in 1 file"));
    assert!(handoff.text.contains("Rename `x`") && !handoff.text.contains("Fix `a`"));

    let gone = h
        .service
        .compose_handoff(
            &comments.review,
            &HandoffScope::Comments(comment_ids(&[&"missing".to_owned()])),
        )
        .await
        .unwrap_err();
    assert!(matches!(gone, AppError::NotFound(_)), "{gone}");
}

#[tokio::test]
async fn a_resolved_discussion_is_still_carried_and_says_it_is_resolved() {
    let (h, _review, comments) = commented().await;
    let discussion = h
        .service
        .discussions(&comments.review, None)
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.comments.iter().any(|c| c.id == comments.nit))
        .unwrap();
    h.service
        .set_discussion_state(
            &DiscussionId::parse(&discussion.id).unwrap(),
            lattice_core::domain::git_review::DiscussionState::Resolved,
        )
        .await
        .unwrap();

    let handoff = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::All)
        .await
        .unwrap();

    assert!(
        handoff
            .text
            .contains("### `a.rs:1` (head) · Nit · resolved\n"),
        "{}",
        handoff.text
    );
}

#[tokio::test]
async fn a_review_with_nothing_to_hand_over_says_so() {
    let (h, review) = feature_review().await;
    let (review_id, _) = ids(&review);

    for scope in [HandoffScope::Unsent, HandoffScope::All] {
        let refusal = h
            .service
            .compose_handoff(&review_id, &scope)
            .await
            .unwrap_err();
        assert!(matches!(refusal, AppError::InvalidInput(_)), "{refusal}");
    }
    let unknown = h
        .service
        .compose_handoff(&ReviewId::parse("nope").unwrap(), &HandoffScope::All)
        .await
        .unwrap_err();
    assert!(matches!(unknown, AppError::NotFound(_)), "{unknown}");
}

#[tokio::test]
async fn the_export_is_the_same_text_with_a_title_and_the_comparison() {
    let (h, review, comments) = commented().await;
    let message = h
        .service
        .compose_handoff(&comments.review, &HandoffScope::All)
        .await
        .unwrap();

    let export = h
        .service
        .export_markdown(&comments.review, &HandoffScope::All)
        .await
        .unwrap();

    let body_from = |text: &str| text[text.find("\n## a.rs").unwrap()..].to_owned();
    assert_eq!(
        body_from(&export),
        body_from(&message.text),
        "one format, two headings"
    );
    assert!(export.starts_with(&format!(
        "# Review: {}\n\n{} · {} · round 1 · 3 comments in 2 files\n",
        review.title,
        repository_of(&h),
        "feat against the default branch",
    )));
}

#[tokio::test]
async fn review_with_ai_asks_for_a_read_of_each_file_and_drafts_by_kind() {
    let (h, review) = feature_review().await;
    let (review_id, _) = ids(&review);

    let message = h
        .service
        .compose_ai_pass(&review_id, &Filter::default())
        .await
        .unwrap();

    let expected_start = format!(
        "Please review the change in this review (\"{}\", round 1). Go through these 2 files:\n\n\
         - M a.rs +2 −1\n\
         - A c.md +1 −0\n\n\
         Active review lens: Auto (general). Focus on substance, clarity, logic, completeness, \
         internal consistency, and errors or omissions.\n\n\
         Read each file's diff with review_diff,",
        review.title
    );
    assert!(message.starts_with(&expected_start), "{message}");
    for needle in [
        "propose_comment",
        "comment, question, must_fix, nit, praise",
        "must_fix for a defect or a risk that has to change",
        "finish with a short summary",
    ] {
        assert!(message.contains(needle), "{needle}: {message}");
    }
}

#[tokio::test]
async fn review_with_ai_names_only_the_files_the_filter_shows_and_says_what_it_left_out() {
    let (h, review) = feature_review().await;
    let (review_id, _) = ids(&review);
    let markdown_only = Filter {
        include: vec![GlobPattern::parse("*.md").unwrap()],
        ..Filter::default()
    };

    let message = h
        .service
        .compose_ai_pass(&review_id, &markdown_only)
        .await
        .unwrap();

    assert!(
        message.contains(
            "Go through this file:\n\n- A c.md +1 −0\n\n\
             The filter leaves out 1 file outside its path patterns.\n\n\
             Active review lens: Auto (editorial). Focus on prose clarity, structure, argument \
             strength, pacing, conciseness, consistency, and tone.\n\n\
             Read each file's diff"
        ),
        "{message}"
    );
    assert!(!message.contains("a.rs"));

    let nothing = Filter {
        include: vec![GlobPattern::parse("*.zzz").unwrap()],
        ..Filter::default()
    };
    let refusal = h
        .service
        .compose_ai_pass(&review_id, &nothing)
        .await
        .unwrap_err();
    assert!(
        refusal.to_string().contains("The filter shows no files"),
        "{refusal}"
    );
}
