//! What the container gives a turn: a tutor chat its course, a folder's thread
//! its folder, any other chat nothing.
use super::Container;
use crate::features::conversation::chat::ports::ChatStorage;
use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};
use lattice_core::application::contracts::explorer::ExplorerFocusDto;
use lattice_core::application::contracts::tools::FunctionCall;
use lattice_core::application::contracts::turn_focus::TurnFocus;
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

fn names() -> std::sync::Arc<lattice_core::application::services::model_contract::kept::TurnNames> {
    std::sync::Arc::new(
        lattice_core::application::services::model_contract::kept::TurnNames::unstored(),
    )
}
