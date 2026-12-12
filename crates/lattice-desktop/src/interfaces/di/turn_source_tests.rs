//! What the container gives a turn: a tutor chat its course, a folder's thread
//! its folder, a review's chat the review beside its folder, any other chat
//! nothing.
use super::Container;
use crate::features::conversation::chat::ports::ChatStorage;
use crate::features::conversation::code_tangent::{CodeAnchor, CodeAnchorParts, CodeSurface};
use crate::features::conversation::repository::ConversationRepository;
use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};
use lattice_core::application::contracts::explorer::ExplorerFocusDto;
use lattice_core::application::contracts::tools::FunctionCall;
use lattice_core::application::contracts::turn_focus::TurnFocus;
use lattice_core::domain::git_review::{ComparisonSpec, ReviewId};
use lattice_core::shared::persistence::Database;
use serde_json::json;
use std::sync::Arc;

/// A container over a migrated database, holding an accepted course, a plain
/// chat, a tutor chat of the course and a folder's thread.
async fn container_with_chats(data: &std::path::Path) -> anyhow::Result<(Container, Database)> {
    let database = DatabaseConnection::new(data.join("app.db")).await?;
    initialize_database(database.database()).await?;
    let db = database.database().clone();
    let container = Container::new(
        db.clone(),
        None,
        "http://127.0.0.1:1",
        "test-model",
        data.to_path_buf(),
        Arc::default(),
    )
    .await?;
    let program = uuid::Uuid::new_v4().to_string();
    let mut tx = db.begin_write().await?;
    sqlx::query("INSERT INTO learning_programs(id,title,goal,status,revision,prior_knowledge,minutes_per_session,model_name,created_at) VALUES(?,'Bound course','Learn it','active',1,'',30,'test',1)")
        .bind(&program)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let folder = data.to_string_lossy().into_owned();
    let mut tx = db.begin_write().await?;
    for (id, root, course) in [
        ("plain", None, None),
        ("tutor", None, Some(&program)),
        ("folder", Some(&folder), None),
    ] {
        sqlx::query(
            "INSERT INTO conversations (id,title,explorer_root,program_id) VALUES (?,?,?,?)",
        )
        .bind(id)
        .bind(id)
        .bind(root)
        .bind(course)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok((container, db))
}

#[tokio::test]
async fn a_turn_gets_the_course_or_folder_its_chat_is_bound_to() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let (container, _) = container_with_chats(data.path()).await?;

    assert!(container
        .turn_source("plain", &TurnFocus::default(), names())
        .await?
        .is_none());

    let folder = container
        .turn_source("folder", &TurnFocus::default(), names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a folder's thread reads its folder"))?;
    assert!(!folder.owns_tool("search_course"));

    let course = container
        .turn_source("tutor", &TurnFocus::default(), names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a tutor chat reads its course"))?;
    for tool in [
        "search_course",
        "read_course_source",
        "course_outline",
        "due_reviews",
        "ask_card",
        "record_recall",
        "save_card",
        "save_note",
    ] {
        assert!(course.owns_tool(tool), "{tool}");
    }
    let outline = course
        .execute_tool(FunctionCall::new("1", "course_outline", json!({})), 2_000)
        .await?;
    assert!(outline.success, "{:?}", outline.error_message);
    assert!(
        outline
            .data
            .and_then(|data| data.as_str().map(str::to_owned))
            .is_some_and(|text| text.contains("Bound course")),
        "it reads the course from the container's database"
    );
    Ok(())
}

/// The file the request says is open reaches the folder's turn, which shows it
/// to the model; a request that names none gives a turn that shows no file.
#[tokio::test]
async fn a_folders_turn_shows_the_open_file_its_focus_names() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let (container, _) = container_with_chats(data.path()).await?;
    std::fs::write(data.path().join("notes.txt"), "first line\nsecond line\n")?;
    let focus = TurnFocus {
        explorer: Some(ExplorerFocusDto {
            open_path: Some("notes.txt".to_string()),
            selection: None,
        }),
        ..TurnFocus::default()
    };

    let focused = container
        .turn_source("folder", &focus, names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a folder's thread reads its folder"))?;
    let shown = focused.context_block(4_000, false, None).await?;
    assert!(
        shown.contains("notes.txt (2 lines)") && shown.contains("second line"),
        "the open file is shown: {shown}"
    );

    let unfocused = container
        .turn_source("folder", &TurnFocus::default(), names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a folder's thread reads its folder"))?;
    let shown = unfocused.context_block(4_000, false, None).await?;
    assert!(!shown.contains("Open file"), "no file is open: {shown}");
    Ok(())
}

/// A tangent on code is about its own lines. The file Explorer has open is not
/// what it asks about, so the turn shows the tangent's lines and not that file;
/// a tangent on a commit shows no file at all, since the folder may hold other
/// code there, and the quoted lines open its transcript.
#[tokio::test]
async fn a_code_tangents_turn_shows_its_own_lines_not_the_file_open_beside_it() -> anyhow::Result<()>
{
    let data = tempfile::tempdir()?;
    let (container, db) = container_with_chats(data.path()).await?;
    std::fs::write(data.path().join("notes.txt"), "first line\nsecond line\n")?;
    std::fs::write(data.path().join("a.txt"), "alpha\nbeta\ngamma\ndelta\n")?;
    let root = data.path().to_string_lossy().into_owned();
    let tangents = ConversationRepository::new(db);
    let open_elsewhere = TurnFocus {
        explorer: Some(ExplorerFocusDto {
            open_path: Some("notes.txt".to_string()),
            selection: None,
        }),
        ..TurnFocus::default()
    };
    let anchor = |revision: Option<&str>| {
        CodeAnchor::new(CodeAnchorParts {
            root: root.clone(),
            path: "a.txt".into(),
            start_line: 2,
            line_count: 2,
            revision: revision.map(str::to_owned),
            excerpt: "beta\ngamma\n".into(),
            surface: CodeSurface::Explorer,
            review_id: None,
        })
    };

    let working_tree = tangents
        .create_code_tangent("folder", &anchor(None)?)
        .await?;
    let shown = container
        .turn_source(&working_tree.conversation_id, &open_elsewhere, names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a tangent on code reads its folder"))?
        .context_block(4_000, false, None)
        .await?;
    assert!(
        shown.contains("lines 2–3") && shown.contains("beta") && shown.contains("gamma"),
        "the tangent's lines are shown: {shown}"
    );
    assert!(
        !shown.contains("second line") && !shown.contains("alpha"),
        "neither the open file nor the lines around: {shown}"
    );

    let at_a_commit = tangents
        .create_code_tangent(
            "folder",
            &anchor(Some("3fa9c1d0e7b2a8c4d5e6f7a8b9c0d1e2f3a4b5c6"))?,
        )
        .await?;
    let shown = container
        .turn_source(&at_a_commit.conversation_id, &open_elsewhere, names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a tangent on code reads its folder"))?
        .context_block(4_000, false, None)
        .await?;
    assert!(!shown.contains("Open file"), "no file is shown: {shown}");
    Ok(())
}

/// A binding that cannot be read is an error the turn fails with, never a
/// plain chat's turn.
#[tokio::test]
async fn a_course_binding_that_cannot_be_read_is_an_error_not_a_plain_chat() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let (container, db) = container_with_chats(data.path()).await?;
    let mut tx = db.begin_write().await?;
    sqlx::query("DROP TABLE learning_tangents")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let turn = container
        .turn_source("tutor", &TurnFocus::default(), names())
        .await;

    assert!(turn.is_err(), "an unreadable course binding gave {turn:?}");
    Ok(())
}

#[tokio::test]
async fn a_folder_binding_that_cannot_be_read_is_an_error_not_a_plain_chat() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let (container, db) = container_with_chats(data.path()).await?;
    let mut tx = db.begin_write().await?;
    sqlx::query("ALTER TABLE conversations RENAME COLUMN explorer_root TO moved_root")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let turn = container
        .turn_source("folder", &TurnFocus::default(), names())
        .await;

    assert!(turn.is_err(), "an unreadable folder binding gave {turn:?}");
    Ok(())
}

/// A repository on disk with one file in it that no commit holds.
fn repository_with_a_file(folder: &std::path::Path) -> anyhow::Result<()> {
    let status = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(folder)
        .status()?;
    anyhow::ensure!(status.success(), "git init failed");
    std::fs::write(folder.join("a.txt"), "first line\nsecond line\n")?;
    Ok(())
}

/// A review of the repository's uncommitted files, and a thread of its folder
/// bound to it. Returns the review's id.
async fn review_thread(
    container: &Container,
    db: &Database,
    repository: &std::path::Path,
) -> anyhow::Result<String> {
    repository_with_a_file(repository)?;
    let root = std::fs::canonicalize(repository)?
        .to_string_lossy()
        .into_owned();
    let review = container
        .git_review()
        .create(&root, ComparisonSpec::Uncommitted { untracked: true }, None)
        .await?;
    let mut tx = db.begin_write().await?;
    sqlx::query(
        "INSERT INTO conversations (id,title,explorer_root,review_id) VALUES ('review-thread','review',?,?)",
    )
    .bind(&root)
    .bind(&review.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(review.id)
}

/// A thread bound to a review reads the review beside its folder: the
/// review's tools and the folder's, the review's policy, and a block that has
/// both.
#[tokio::test]
async fn a_review_s_thread_gets_the_review_turn_over_its_folder() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let repository = tempfile::tempdir()?;
    let (container, db) = container_with_chats(data.path()).await?;
    review_thread(&container, &db, repository.path()).await?;

    let review = container
        .turn_source("review-thread", &TurnFocus::default(), names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("a review's thread reads its review"))?;

    for tool in [
        "review_files",
        "review_diff",
        "propose_comment",
        "read_file",
    ] {
        assert!(review.owns_tool(tool), "{tool}");
    }
    assert!(!review.owns_tool("search_course"));
    assert!(review.reads_only("review_diff") && review.reads_only("read_file"));
    assert!(!review.reads_only("propose_comment"));
    assert_eq!(review.policy().tool_rounds, 16);
    let block = review.context_block(8_000, true, None).await?;
    assert!(
        block.contains("Reviewing") && block.contains("a.txt") && block.contains("Top level:"),
        "the review's block comes with the folder's: {block}"
    );
    Ok(())
}

/// A review whose folder has gone cannot be read; the thread runs as it would
/// have before the review, and a thread of a folder that is gone is a plain
/// chat.
#[tokio::test]
async fn a_review_whose_repository_has_gone_runs_without_the_review() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let parent = tempfile::tempdir()?;
    let repository = parent.path().join("project");
    std::fs::create_dir(&repository)?;
    let (container, db) = container_with_chats(data.path()).await?;
    review_thread(&container, &db, &repository).await?;
    std::fs::remove_dir_all(&repository)?;

    let turn = container
        .turn_source("review-thread", &TurnFocus::default(), names())
        .await?;

    assert!(
        turn.is_none(),
        "a folder that is gone gives neither a review nor a folder turn"
    );
    Ok(())
}

/// Deleting a review leaves its threads as the folder's own: they read the
/// folder, and no longer the review.
#[tokio::test]
async fn a_deleted_review_leaves_its_thread_a_folder_thread() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let repository = tempfile::tempdir()?;
    let (container, db) = container_with_chats(data.path()).await?;
    let review = review_thread(&container, &db, repository.path()).await?;
    container
        .git_review()
        .delete(&container, &ReviewId::parse(&review)?, false)
        .await?;

    let folder = container
        .turn_source("review-thread", &TurnFocus::default(), names())
        .await?
        .ok_or_else(|| anyhow::anyhow!("the thread still reads its folder"))?;

    assert!(folder.owns_tool("read_file"));
    assert!(!folder.owns_tool("review_diff"));
    assert_eq!(folder.policy().tool_rounds, 10);
    Ok(())
}

fn names() -> std::sync::Arc<lattice_core::application::services::model_contract::kept::TurnNames> {
    std::sync::Arc::new(
        lattice_core::application::services::model_contract::kept::TurnNames::unstored(),
    )
}
