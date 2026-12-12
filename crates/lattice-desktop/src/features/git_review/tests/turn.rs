//! A conversation bound to a review: binding and what it refuses, and the turn
//! the chat gives such a conversation.
//!
//! The fixtures here (a repository where `feat` changed `a.rs` and added
//! `c.md` since `main`, reviewed as a branch, and a conversation bound to the
//! review) are the ones the tool, block and handoff tests use too.

use super::support::{ids, Harness};
use crate::features::git_review::prompt::FOLDER_NOTE;
use crate::features::git_review::turn::ReviewTurn;
use async_trait::async_trait;
use lattice_core::application::contracts::git_review::{
    GitReviewDto, GitReviewFocusDto, LineSpanDto, SideDto,
};
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::turn_source::{TurnSourcePolicy, TurnSourcePort};
use lattice_core::application::ports::ToolDefinition;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{Markers, Place};
use lattice_core::application::services::model_contract::shown::Kind;
use lattice_core::application::services::tool_handles::{FolderFile, SourceResult};
use lattice_core::domain::git_review::{ComparisonSpec, RevSpec};
use lattice_core::shared::{AppError, Result};
use serde_json::{json, Value};
use std::sync::Arc;

/// The conversation the fixtures bind to the review.
pub(super) const CHAT: &str = "chat-1";

pub(super) const A_BEFORE: &str = "fn x() {\n    let a = 1;\n    use_it(a);\n}\n";
pub(super) const A_AFTER: &str = "fn x() {\n    let a = 2;\n    log(a);\n    use_it(a);\n}\n";

/// `feat` changed `a.rs` and added `c.md` since `main`, and is reviewed as a
/// branch against the default branch.
pub(super) async fn feature_review() -> (Harness, GitReviewDto) {
    let h = Harness::new().await;
    let c1 = h
        .repo
        .add_commit(None, &[("a.rs", A_BEFORE), ("b.rs", "keep\n")]);
    h.repo.set_branch("main", &c1);
    let c2 = h.repo.add_commit(
        Some(&c1),
        &[("a.rs", A_AFTER), ("b.rs", "keep\n"), ("c.md", "# Title\n")],
    );
    h.repo.set_branch("feat", &c2);
    h.repo.check_out("feat");
    let review = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Branch {
                head: RevSpec::parse("feat").unwrap(),
                base: None,
            },
            None,
        )
        .await
        .unwrap();
    (h, review)
}

/// The conversation `CHAT`, as an Explorer thread of the repository's folder.
pub(super) async fn explorer_thread(h: &Harness, id: &str) {
    sqlx::query("INSERT INTO conversations (id, title, explorer_root) VALUES (?, ?, ?)")
        .bind(id)
        .bind(id)
        .bind(&h.root)
        .execute(&h.pool)
        .await
        .unwrap();
}

/// A chat about the review, bound the way the page binds one.
pub(super) async fn bound_chat(h: &Harness, review: &GitReviewDto) {
    explorer_thread(h, CHAT).await;
    let (review, _) = ids(review);
    h.service.bind_conversation(CHAT, &review).await.unwrap();
}

pub(super) fn names() -> Arc<TurnNames> {
    Arc::new(TurnNames::unstored())
}

/// What the page sends when a column is focused.
pub(super) fn focus_on(review: &GitReviewDto, path: &str, lines: (u32, u32)) -> GitReviewFocusDto {
    GitReviewFocusDto {
        review_id: review.id.clone(),
        snapshot_id: review.snapshot.id.clone(),
        path: Some(path.to_owned()),
        side: Some(SideDto::Head),
        selection: Some(LineSpanDto {
            start: lines.0,
            count: lines.1,
        }),
        visible_paths: Vec::new(),
        filter: None,
    }
}

/// The turn of the bound chat, with no folder turn beneath it.
pub(super) async fn open_turn(
    h: &Harness,
    focus: Option<&GitReviewFocusDto>,
    inner: Option<Arc<dyn TurnSourcePort>>,
) -> ReviewTurn {
    ReviewTurn::resolve(&h.service, CHAT, focus, names(), inner)
        .await
        .unwrap()
        .expect("the chat is bound to a review that can be read")
}

/// What a source tool's result says, whether it carries text or text and the
/// call that reads on.
pub(super) fn said(result: &FunctionResult) -> String {
    assert!(result.success, "{:?}", result.error_message);
    let data = result.data.as_ref().expect("a result has data");
    match SourceResult::from_data(data).unwrap().body {
        lattice_core::application::services::tool_handles::SourceBody::Text(text) => text,
        other => panic!("not text: {other:?}"),
    }
}

/// What a refused call tells the model.
pub(super) fn refused(result: &FunctionResult) -> String {
    assert!(!result.success, "expected a refusal, got {:?}", result.data);
    result.error_message.clone().unwrap_or_default()
}

pub(super) async fn run(turn: &ReviewTurn, tool: &str, arguments: Value) -> FunctionResult {
    turn.execute_tool(FunctionCall::new("call", tool, arguments), 20_000)
        .await
        .unwrap()
}

/// A folder's turn that only says what it was asked.
#[derive(Debug)]
pub(super) struct FakeFolder;

#[async_trait]
impl TurnSourcePort for FakeFolder {
    fn policy(&self) -> TurnSourcePolicy {
        TurnSourcePolicy {
            routes_to_library: false,
            offers_library_tools: false,
            offers_outside_tools: true,
            infers_intent: false,
            verifies_cited_only: true,
            drops_session_talk: false,
            tool_rounds: 10,
            evidence_template: None,
        }
    }

    fn owns_tool(&self, tool: &str) -> bool {
        tool == "read_file"
    }

    fn reads_only(&self, tool: &str) -> bool {
        tool == "read_file"
    }

    fn activity_label(&self, tool: &str, _arguments: &Value) -> String {
        format!("The folder's step for {tool}")
    }

    fn add_tools(&self, tools: &mut Vec<ToolDefinition>) {
        if !tools.iter().any(|tool| tool.name == "read_file") {
            tools.push(ToolDefinition {
                name: "read_file".to_owned(),
                description: String::new(),
                parameters: json!({}),
            });
        }
    }

    async fn context_block(
        &self,
        max_chars: usize,
        _tools_offered: bool,
        _question: Option<&str>,
    ) -> Result<String> {
        Ok(format!("FOLDER BLOCK with room for {max_chars}"))
    }

    fn reply_markers(&self, markers: Markers) -> Markers {
        markers.of_lines::<FolderFile>(Place::Inline)
    }

    fn old_references(&self, reply: String) -> Result<String> {
        Ok(reply.replace("old", "new"))
    }

    async fn execute_tool(&self, call: FunctionCall, _max_chars: usize) -> Result<FunctionResult> {
        Ok(FunctionResult::success(
            SourceResult::text(format!("the folder ran {}", call.name), None).into_data()?,
        ))
    }
}

fn folder() -> Option<Arc<dyn TurnSourcePort>> {
    Some(Arc::new(FakeFolder))
}

#[tokio::test]
async fn a_chat_of_the_reviews_folder_is_bound_to_the_review() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;

    let bound: Option<String> =
        sqlx::query_scalar("SELECT review_id FROM conversations WHERE id = ?")
            .bind(CHAT)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(bound.as_deref(), Some(review.id.as_str()));

    // A retry after a failed bind is no change.
    let (id, _) = ids(&review);
    h.service.bind_conversation(CHAT, &id).await.unwrap();
}

#[tokio::test]
async fn a_chat_is_bound_only_to_a_review_it_can_read() {
    let (h, review) = feature_review().await;
    let (id, _) = ids(&review);

    // No such conversation.
    let missing = h
        .service
        .bind_conversation("nobody", &id)
        .await
        .unwrap_err();
    assert!(matches!(missing, AppError::NotFound(_)), "{missing}");

    // A chat that is not about the review's folder.
    sqlx::query("INSERT INTO conversations (id, title) VALUES ('plain', 'plain')")
        .execute(&h.pool)
        .await
        .unwrap();
    let plain = h.service.bind_conversation("plain", &id).await.unwrap_err();
    assert!(
        matches!(&plain, AppError::InvalidInput(message) if message.contains("review's folder")),
        "{plain}"
    );
    sqlx::query("INSERT INTO conversations (id, title, explorer_root) VALUES ('elsewhere', 'e', '/somewhere/else')")
        .execute(&h.pool)
        .await
        .unwrap();
    assert!(h.service.bind_conversation("elsewhere", &id).await.is_err());

    // No such review.
    explorer_thread(&h, "folder-thread").await;
    let gone = lattice_core::domain::git_review::ReviewId::parse("no-such-review").unwrap();
    let error = h
        .service
        .bind_conversation("folder-thread", &gone)
        .await
        .unwrap_err();
    assert!(matches!(error, AppError::NotFound(_)), "{error}");

    // A chat that reads one review is not moved to another.
    h.service
        .bind_conversation("folder-thread", &id)
        .await
        .unwrap();
    let other = h
        .service
        .create(
            &h.root,
            ComparisonSpec::Commit {
                commit: RevSpec::parse("feat").unwrap(),
            },
            None,
        )
        .await
        .unwrap();
    let (other, _) = ids(&other);
    let moved = h
        .service
        .bind_conversation("folder-thread", &other)
        .await
        .unwrap_err();
    assert!(moved.to_string().contains("another review"), "{moved}");

    let still: Option<String> =
        sqlx::query_scalar("SELECT review_id FROM conversations WHERE id = 'folder-thread'")
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(still.as_deref(), Some(review.id.as_str()));
}

#[tokio::test]
async fn a_conversation_bound_to_no_review_has_no_review_turn() {
    let (h, _) = feature_review().await;
    explorer_thread(&h, "folder-thread").await;

    let turn = ReviewTurn::resolve(&h.service, "folder-thread", None, names(), None)
        .await
        .unwrap();
    assert!(turn.is_none());
    let unknown = ReviewTurn::resolve(&h.service, "nobody", None, names(), None)
        .await
        .unwrap();
    assert!(unknown.is_none());
}

#[tokio::test]
async fn a_review_that_was_deleted_leaves_its_chat_a_folder_thread() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let (id, _) = ids(&review);

    h.service
        .delete(&super::support::RecordedThreads::default(), &id, false)
        .await
        .unwrap();

    let turn = ReviewTurn::resolve(&h.service, CHAT, None, names(), folder())
        .await
        .unwrap();
    assert!(turn.is_none(), "the chat has no review to read");
}

#[tokio::test]
async fn a_review_whose_folder_is_gone_gives_no_turn() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    std::fs::remove_dir_all(&h.root).unwrap();

    let turn = ReviewTurn::resolve(&h.service, CHAT, None, names(), folder())
        .await
        .unwrap();

    assert!(turn.is_none(), "a folder that is gone cannot be reviewed");
}

#[tokio::test]
async fn the_review_turn_is_the_reviews_policy_with_the_folders_tools_beside_its_own() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, folder()).await;

    assert_eq!(turn.policy().tool_rounds, 16);
    assert!(turn.policy().verifies_cited_only && !turn.policy().routes_to_library);
    assert!(turn.policy().evidence_template.is_some());

    for tool in [
        "review_files",
        "review_diff",
        "read_version",
        "review_history",
        "show_commit",
        "blame_lines",
        "list_discussions",
        "propose_comment",
        "reply_to_discussion",
        "read_file",
    ] {
        assert!(turn.owns_tool(tool), "{tool}");
    }
    assert!(!turn.owns_tool("search_course") && !turn.owns_tool("web_search"));

    // Only the two that draft run alone.
    for tool in ["review_files", "review_diff", "blame_lines", "read_file"] {
        assert!(turn.reads_only(tool), "{tool}");
    }
    for tool in ["propose_comment", "reply_to_discussion", "web_search"] {
        assert!(!turn.reads_only(tool), "{tool}");
    }

    assert_eq!(
        turn.activity_label("review_diff", &json!({"path": "a.rs"})),
        "Read the diff of a.rs"
    );
    assert_eq!(
        turn.activity_label("read_file", &json!({})),
        "The folder's step for read_file"
    );
}

#[tokio::test]
async fn each_tool_is_offered_once_with_the_folders_first() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, folder()).await;

    let mut offered = vec![ToolDefinition {
        name: "web_search".to_owned(),
        description: String::new(),
        parameters: json!({}),
    }];
    turn.add_tools(&mut offered);
    turn.add_tools(&mut offered);

    let names: Vec<&str> = offered.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names.first(), Some(&"web_search"));
    assert_eq!(names.get(1), Some(&"read_file"));
    assert_eq!(names.get(2), Some(&"review_files"));
    assert_eq!(names.len(), 1 + 1 + 9, "{names:?}");
}

#[tokio::test]
async fn a_call_goes_to_the_source_that_owns_the_tool() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, folder()).await;

    let folder = run(&turn, "read_file", json!({})).await;
    assert_eq!(said(&folder), "the folder ran read_file");
    let review = run(&turn, "review_files", json!({})).await;
    assert!(said(&review).contains("a.rs"), "{}", said(&review));

    let alone = open_turn(&h, None, None).await;
    let unknown = run(&alone, "read_file", json!({})).await;
    assert!(refused(&unknown).contains("no tool named read_file"));
}

#[tokio::test]
async fn the_block_is_the_reviews_then_the_folders_in_what_room_is_left() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let turn = open_turn(&h, None, folder()).await;

    let block = turn.context_block(10_000, true, None).await.unwrap();

    let introduced = format!("\n\n{}\nFOLDER BLOCK", FOLDER_NOTE);
    let (reviewing, folder_block) = block.split_once(&introduced).unwrap();
    assert!(
        reviewing.starts_with("How to answer about the change:"),
        "{reviewing}"
    );
    let room: usize = folder_block
        .trim_start_matches(" with room for ")
        .parse()
        .unwrap();
    assert_eq!(
        room,
        10_000 - reviewing.len() - FOLDER_NOTE.len() - 2,
        "the folder gets the rest, after its introduction"
    );
    assert!(
        reviewing.len() <= 6_000,
        "the review's block stays within its share"
    );

    let alone = open_turn(&h, None, None).await;
    let block = alone.context_block(10_000, true, None).await.unwrap();
    assert!(!block.contains("FOLDER BLOCK") && !block.contains(FOLDER_NOTE));
}

#[tokio::test]
async fn a_reply_may_point_at_a_version_of_a_file_and_at_the_folders_files() {
    use lattice_core::application::services::model_contract::reply::{split, Piece};
    use lattice_core::application::services::tool_handles::RevisionFile;

    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let names = names();
    let turn = ReviewTurn::resolve(&h.service, CHAT, None, Arc::clone(&names), folder())
        .await
        .unwrap()
        .unwrap();
    // The tool shows the two versions, so the conversation names them.
    let diff = run(&turn, "review_diff", json!({"path": "a.rs"})).await;
    assert!(
        said(&diff).contains("base [r1] head [r2]"),
        "{}",
        said(&diff)
    );
    names.name(FolderFile("src/lib.rs".to_owned())).unwrap();

    let markers = turn.reply_markers(Markers::new());
    let pieces = names.with(|scope| split(scope, markers, "See [r2:2-3] and [f1:4]."));

    let prefixes: Vec<&str> = pieces
        .iter()
        .filter_map(|piece| match piece {
            Piece::Reference(reference) => Some(reference.prefix),
            Piece::Text(_) => None,
        })
        .collect();
    assert_eq!(prefixes, [RevisionFile::PREFIX, FolderFile::PREFIX]);
}

#[tokio::test]
async fn an_old_reply_is_read_by_the_folders_source() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;

    let with_folder = open_turn(&h, None, folder()).await;
    assert_eq!(
        with_folder
            .old_references("an old reply".to_owned())
            .unwrap(),
        "an new reply"
    );
    let alone = open_turn(&h, None, None).await;
    assert_eq!(
        alone.old_references("an old reply".to_owned()).unwrap(),
        "an old reply"
    );
}

#[tokio::test]
async fn a_focus_on_an_earlier_round_is_dropped_without_a_word() {
    let (h, review) = feature_review().await;
    bound_chat(&h, &review).await;
    let mut stale = focus_on(&review, "a.rs", (2, 2));
    stale.snapshot_id = "an-earlier-round".to_owned();

    let turn = open_turn(&h, Some(&stale), None).await;
    let block = turn.context_block(10_000, true, None).await.unwrap();
    assert!(!block.contains("In focus"), "{block}");

    let fresh = focus_on(&review, "a.rs", (2, 2));
    let turn = open_turn(&h, Some(&fresh), None).await;
    let block = turn.context_block(10_000, true, None).await.unwrap();
    assert!(block.contains("In focus: a.rs"), "{block}");

    let mut gone = focus_on(&review, "not-in-the-round.rs", (1, 1));
    gone.path = Some("not-in-the-round.rs".to_owned());
    let turn = open_turn(&h, Some(&gone), None).await;
    let block = turn.context_block(10_000, true, None).await.unwrap();
    assert!(
        !block.contains("In focus"),
        "a file the round does not hold is no focus: {block}"
    );
}
