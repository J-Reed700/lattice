//! Export conversations and journal pages as Markdown files or one JSON file.
//!
//! The output root is always `Container::exports_path()` — the caller does not
//! get to choose it. `plugin_export_*` is webview-callable, so an arbitrary
//! destination would make export an arbitrary-write primitive for the renderer
//! (the same reasoning that confines `create_backup` to the backups folder).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::features::backup::export_repository::{
    ExportConversationRow, ExportImageRow, ExportMessageRow, ExportNoteRow, ExportRepository,
};
use lattice_core::domain::conversation::ChatModelChoice;
use lattice_core::shared::error::AppError;

/// What an export actually wrote.
#[derive(Debug, Clone)]
pub struct ExportSummary {
    /// The timestamped directory the files landed in.
    pub output_dir: String,
    pub conversations: usize,
    pub journal_pages: usize,
}

impl ExportSummary {
    /// Conversations plus journal pages — the number the toast names.
    pub fn count(&self) -> usize {
        self.conversations + self.journal_pages
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    /// `pretty` is the caller's `plugin_export_json` flag. It has to reach the
    /// serialiser or the argument is a control that changes nothing.
    Json {
        pretty: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonMessage {
    id: String,
    role: String,
    content: String,
    created_at: String,
    /// The model that answered, as the turn recorded it. Absent from user
    /// messages and from answers written before turns recorded it.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<serde_json::Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonConversation {
    id: String,
    title: String,
    model_choice: ChatModelChoice,
    created_at: String,
    updated_at: String,
    messages: Vec<JsonMessage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonNote {
    id: String,
    title: String,
    content: String,
    created_at: String,
    updated_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonExport {
    exported_at: String,
    app_version: String,
    conversations: Vec<JsonConversation>,
    journal_pages: Vec<JsonNote>,
}

/// Lowercase, non-alphanumerics collapsed to `-`, capped at 60 characters.
///
/// Always suffixed with the first 8 characters of the id by `export_file_name`,
/// so two identically titled notes cannot collide — and so a title like
/// `../../etc/passwd` can never contribute a path separator.
fn sanitize_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut last_was_dash = false;

    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash {
            out.push('-');
            last_was_dash = true;
        }
    }

    let trimmed = out.trim_matches('-');
    let capped: String = trimmed.chars().take(60).collect();
    let capped = capped.trim_matches('-').to_string();

    if capped.is_empty() {
        "untitled".to_string()
    } else {
        capped
    }
}

fn short_id(id: &str) -> String {
    let short: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if short.is_empty() {
        "00000000".to_string()
    } else {
        short
    }
}

fn export_file_name(title: &str, id: &str) -> String {
    format!("{}-{}.md", sanitize_title(title), short_id(id))
}

fn role_label(role: &str) -> &'static str {
    match role {
        "user" => "You",
        "assistant" => "Lattice",
        _ => "System",
    }
}

fn date_only(timestamp: &str) -> &str {
    timestamp.split('T').next().unwrap_or(timestamp)
}

/// The chat's own model choice. An unreadable one fails the export rather
/// than being written as the default.
fn model_choice(conversation: &ExportConversationRow) -> Result<ChatModelChoice, AppError> {
    ChatModelChoice::from_column(&conversation.id, conversation.model_choice.as_deref())
}

/// The model that answered a message, from its turn record.
fn answered_by(message: &ExportMessageRow) -> Option<serde_json::Value> {
    let metadata: serde_json::Value = serde_json::from_str(message.metadata.as_deref()?).ok()?;
    metadata.get("turn")?.get("model").cloned()
}

fn timestamp_slug() -> String {
    chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

pub struct ExportConversationsUseCase {
    repo: Arc<ExportRepository>,
    /// Where chat pictures are stored (`~/.lattice/chat-images`); `None`
    /// exports answers with their image links but no picture files.
    chat_images_root: Option<PathBuf>,
}

impl ExportConversationsUseCase {
    pub fn new(repo: Arc<ExportRepository>) -> Self {
        Self {
            repo,
            chat_images_root: None,
        }
    }

    /// Copy the pictures answers show from `root` into the export.
    pub fn with_chat_images_root(mut self, root: PathBuf) -> Self {
        self.chat_images_root = Some(root);
        self
    }

    /// Writes into `output_root/lattice-export-<YYYYMMDD-HHMMSS>/`.
    pub async fn execute(
        &self,
        output_root: PathBuf,
        format: ExportFormat,
    ) -> Result<ExportSummary, AppError> {
        let conversations = self.repo.list_conversations().await?;
        let messages = self.repo.list_messages().await?;
        let notes = self.repo.list_journal_pages().await?;

        let output_dir = output_root.join(format!("lattice-export-{}", timestamp_slug()));
        // repository-barrier-allow: export writes its own output directory.
        tokio::fs::create_dir_all(&output_dir)
            .await
            .map_err(|e| AppError::Other(format!("Failed to create export directory: {}", e)))?;

        let mut by_conversation: BTreeMap<String, Vec<ExportMessageRow>> = BTreeMap::new();
        for message in messages {
            by_conversation
                .entry(message.conversation_id.clone())
                .or_default()
                .push(message);
        }

        match format {
            ExportFormat::Markdown => {
                let mut images: HashMap<String, Vec<ExportImageRow>> = HashMap::new();
                for image in self.repo.list_chat_images().await? {
                    images
                        .entry(image.message_id.clone())
                        .or_default()
                        .push(image);
                }
                let pictures = Pictures {
                    by_message: &images,
                    store_root: self.chat_images_root.as_deref(),
                };
                write_markdown(
                    &output_dir,
                    &conversations,
                    &by_conversation,
                    &notes,
                    &pictures,
                )
                .await?;
            }
            ExportFormat::Json { pretty } => {
                write_json(
                    &output_dir,
                    &conversations,
                    &by_conversation,
                    &notes,
                    pretty,
                )
                .await?;
            }
        }

        Ok(ExportSummary {
            output_dir: output_dir.to_string_lossy().to_string(),
            conversations: conversations.len(),
            journal_pages: notes.len(),
        })
    }
}

/// The pictures answers show, by message id, and where their files are.
struct Pictures<'a> {
    by_message: &'a HashMap<String, Vec<ExportImageRow>>,
    store_root: Option<&'a Path>,
}

/// Folder beside `conversations/` the picture files are copied into.
const IMAGES_DIR: &str = "images";

/// `*Source: <title> — <url> (<license>)*`, leaving out what is unknown.
fn image_source_line(image: &ExportImageRow) -> String {
    let mut line = String::from("*Source: ");
    if let Some(title) = image.source_title.as_deref().filter(|t| !t.is_empty()) {
        line.push_str(title);
        line.push_str(" — ");
    }
    if let Some(url) = image.source_url.as_deref() {
        line.push_str(url);
    }
    if let Some(license) = image.license.as_deref().filter(|l| !l.is_empty()) {
        line.push_str(&format!(" ({license})"));
    }
    line.push('*');
    line
}

/// The answer with each `![c](img-N)` pointing at the copied file
/// (`../images/<id>.<ext>`, relative to `conversations/`) and the picture's
/// source line under the line that shows it. A question's attached pictures
/// (`att-N`, never written in its text) follow the text, one line each.
fn with_exported_images(content: &str, images: &[ExportImageRow]) -> String {
    let mut out = with_found_images(content, images);
    for image in images
        .iter()
        .filter(|image| image.image_ref.starts_with("att-"))
    {
        let name = image
            .original_name
            .as_deref()
            .unwrap_or(&image.image_ref)
            .replace(['[', ']'], "");
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!(
            "\n![{name}](../{IMAGES_DIR}/{}.{})\n",
            image.id, image.ext
        ));
    }
    out
}

fn with_found_images(content: &str, images: &[ExportImageRow]) -> String {
    let mut out = String::with_capacity(content.len());
    for line in content.split_inclusive('\n') {
        let mut rewritten = line.to_string();
        let mut sources = Vec::new();
        for image in images {
            let target = format!("]({})", image.image_ref);
            if rewritten.contains(&target) {
                let file = format!("](../{IMAGES_DIR}/{}.{})", image.id, image.ext);
                rewritten = rewritten.replace(&target, &file);
                sources.push(image_source_line(image));
            }
        }
        out.push_str(&rewritten);
        if !sources.is_empty() {
            if !rewritten.ends_with('\n') {
                out.push('\n');
            }
            for source in sources {
                out.push_str(&source);
                out.push('\n');
            }
        }
    }
    out
}

/// Copies the message's picture files into `images/`. A missing file only
/// costs that picture; the answer is still exported.
async fn copy_message_images(
    output_dir: &Path,
    pictures: &Pictures<'_>,
    images: &[ExportImageRow],
) {
    let Some(store_root) = pictures.store_root else {
        return;
    };
    let images_dir = output_dir.join(IMAGES_DIR);
    // repository-barrier-allow: export writes its own output directory.
    if let Err(error) = tokio::fs::create_dir_all(&images_dir).await {
        tracing::warn!(%error, "Could not create the export's images folder");
        return;
    }
    for image in images {
        let name = format!("{}.{}", image.id, image.ext);
        // repository-barrier-allow: export copies the pictures its answers show.
        if let Err(error) = tokio::fs::copy(store_root.join(&name), images_dir.join(&name)).await {
            tracing::warn!(%error, file = %name, "Could not copy a chat image into the export");
        }
    }
}

async fn write_markdown(
    output_dir: &Path,
    conversations: &[ExportConversationRow],
    by_conversation: &BTreeMap<String, Vec<ExportMessageRow>>,
    notes: &[ExportNoteRow],
    pictures: &Pictures<'_>,
) -> Result<(), AppError> {
    let conversations_dir = output_dir.join("conversations");
    let journal_dir = output_dir.join("journal");

    if !conversations.is_empty() {
        // repository-barrier-allow: export writes its own output directory.
        tokio::fs::create_dir_all(&conversations_dir)
            .await
            .map_err(|e| AppError::Other(format!("Failed to create export directory: {}", e)))?;
    }
    if !notes.is_empty() {
        // repository-barrier-allow: export writes its own output directory.
        tokio::fs::create_dir_all(&journal_dir)
            .await
            .map_err(|e| AppError::Other(format!("Failed to create export directory: {}", e)))?;
    }

    for conversation in conversations {
        let messages = by_conversation
            .get(&conversation.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut body = format!(
            "# {}\n\n{} · {} messages\n\n---\n",
            conversation.title,
            date_only(&conversation.created_at),
            messages.len()
        );

        for message in messages {
            let content = match pictures.by_message.get(&message.id) {
                Some(images) if !images.is_empty() => {
                    copy_message_images(output_dir, pictures, images).await;
                    with_exported_images(&message.content, images)
                }
                _ => message.content.clone(),
            };
            let model = answered_by(message);
            let heading = match model.as_ref().and_then(|model| model.get("name")?.as_str()) {
                Some(name) => format!("{} · {name}", role_label(&message.role)),
                None => role_label(&message.role).to_string(),
            };
            body.push_str(&format!("\n## {heading}\n\n{content}\n"));
        }

        let path = conversations_dir.join(export_file_name(&conversation.title, &conversation.id));
        // repository-barrier-allow: export writes the file it just named.
        tokio::fs::write(&path, body)
            .await
            .map_err(|e| AppError::Other(format!("Failed to write export file: {}", e)))?;
    }

    for note in notes {
        let body = format!(
            "# {}\n\n{} · updated {}\n\n---\n\n{}\n",
            note.title,
            date_only(&note.created_at),
            date_only(&note.updated_at),
            note.content
        );

        let path = journal_dir.join(export_file_name(&note.title, &note.id));
        // repository-barrier-allow: export writes the file it just named.
        tokio::fs::write(&path, body)
            .await
            .map_err(|e| AppError::Other(format!("Failed to write export file: {}", e)))?;
    }

    Ok(())
}

async fn write_json(
    output_dir: &Path,
    conversations: &[ExportConversationRow],
    by_conversation: &BTreeMap<String, Vec<ExportMessageRow>>,
    notes: &[ExportNoteRow],
    pretty: bool,
) -> Result<(), AppError> {
    let payload = JsonExport {
        exported_at: chrono::Utc::now().to_rfc3339(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        conversations: conversations
            .iter()
            .map(|conversation| {
                Ok(JsonConversation {
                    id: conversation.id.clone(),
                    title: conversation.title.clone(),
                    model_choice: model_choice(conversation)?,
                    created_at: conversation.created_at.clone(),
                    updated_at: conversation.updated_at.clone(),
                    messages: by_conversation
                        .get(&conversation.id)
                        .map(|messages| {
                            messages
                                .iter()
                                .map(|message| JsonMessage {
                                    id: message.id.clone(),
                                    role: message.role.clone(),
                                    content: message.content.clone(),
                                    created_at: message.created_at.clone(),
                                    model: answered_by(message),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
            .collect::<Result<_, AppError>>()?,
        journal_pages: notes
            .iter()
            .map(|note| JsonNote {
                id: note.id.clone(),
                title: note.title.clone(),
                content: note.content.clone(),
                created_at: note.created_at.clone(),
                updated_at: note.updated_at.clone(),
            })
            .collect(),
    };

    let json = if pretty {
        serde_json::to_string_pretty(&payload)
    } else {
        serde_json::to_string(&payload)
    }
    .map_err(|e| AppError::Serialization(format!("Failed to serialise export: {}", e)))?;

    // repository-barrier-allow: export writes its own output file.
    tokio::fs::write(output_dir.join("lattice-export.json"), json)
        .await
        .map_err(|e| AppError::Other(format!("Failed to write export file: {}", e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::persistence::Database;
    use sqlx::sqlite::SqlitePoolOptions;
    use sqlx::SqlitePool;
    use tempfile::tempdir;

    async fn seeded_pool(seed: bool) -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");

        for statement in [
            "CREATE TABLE conversations (id TEXT PRIMARY KEY, title TEXT NOT NULL, model_choice TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL, is_system_ledger INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE conversation_messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, created_at TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'completed', metadata TEXT)",
            "CREATE TABLE daily_notes_workspace (id TEXT PRIMARY KEY, title TEXT NOT NULL, content TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE chat_images (id TEXT PRIMARY KEY, message_id TEXT, ref TEXT NOT NULL, ext TEXT NOT NULL, source_url TEXT, source_title TEXT, license TEXT, original_name TEXT)",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("create table");
        }

        if seed {
            sqlx::query(
                "INSERT INTO conversations (id, title, model_choice, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind("conv-11111111")
            .bind("Quarterly review")
            .bind(r#"{"kind":"ollama","model":"llama3.2"}"#)
            .bind("2026-09-01T10:00:00Z")
            .bind("2026-09-02T10:00:00Z")
            .execute(&pool)
            .await
            .expect("insert conversation");

            let answered = r#"{"turn":{"model":{"id":"llama3.2","name":"llama3.2","model":{"kind":"ollama","model":"llama3.2"},"origin":"chat_override"}}}"#;
            for (id, role, content, created, metadata) in [
                (
                    "m1",
                    "user",
                    "What did we ship?",
                    "2026-09-01T10:00:00Z",
                    None,
                ),
                (
                    "m2",
                    "assistant",
                    "Three things.",
                    "2026-09-01T10:01:00Z",
                    Some(answered),
                ),
            ] {
                sqlx::query(
                    "INSERT INTO conversation_messages (id, conversation_id, role, content, created_at, status, metadata) VALUES (?, ?, ?, ?, ?, 'completed', ?)",
                )
                .bind(id)
                .bind("conv-11111111")
                .bind(role)
                .bind(content)
                .bind(created)
                .bind(metadata)
                .execute(&pool)
                .await
                .expect("insert message");
            }

            sqlx::query(
                "INSERT INTO daily_notes_workspace (id, title, content, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind("note-22222222")
            .bind("Sep 2 page")
            .bind("- shipped the exporter\n")
            .bind("2026-09-02T09:00:00Z")
            .bind("2026-09-02T18:00:00Z")
            .execute(&pool)
            .await
            .expect("insert note");
        }

        pool
    }

    async fn use_case(seed: bool) -> ExportConversationsUseCase {
        ExportConversationsUseCase::new(Arc::new(ExportRepository::new(Database::new(
            seeded_pool(seed).await,
        ))))
    }

    #[tokio::test]
    async fn markdown_export_writes_one_file_per_conversation_and_note() {
        let dir = tempdir().expect("tempdir");
        let summary = use_case(true)
            .await
            .execute(dir.path().to_path_buf(), ExportFormat::Markdown)
            .await
            .expect("export");

        assert_eq!(summary.conversations, 1);
        assert_eq!(summary.journal_pages, 1);
        assert_eq!(summary.count(), 2);

        let root = PathBuf::from(&summary.output_dir);
        let conversations: Vec<_> = std::fs::read_dir(root.join("conversations"))
            .expect("conversations dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(conversations.len(), 1);

        let body = std::fs::read_to_string(conversations[0].path()).expect("read");
        assert!(body.starts_with("# Quarterly review\n"));
        assert!(body.contains("2026-09-01 · 2 messages"));
        assert!(body.contains("## You\n\nWhat did we ship?"));
        assert!(body.contains("## Lattice · llama3.2\n\nThree things."));

        let notes: Vec<_> = std::fs::read_dir(root.join("journal"))
            .expect("journal dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn markdown_export_sanitises_titles_and_suffixes_the_id() {
        assert_eq!(
            export_file_name("Quarterly Review — Q3!", "conv-11111111"),
            "quarterly-review-q3-conv1111.md"
        );
        assert_eq!(export_file_name("", "abc"), "untitled-abc.md");
        assert_eq!(export_file_name("   ", "abc"), "untitled-abc.md");
    }

    #[tokio::test]
    async fn markdown_export_never_writes_outside_the_output_directory() {
        let dir = tempdir().expect("tempdir");
        let pool = seeded_pool(false).await;
        sqlx::query(
            "INSERT INTO daily_notes_workspace (id, title, content, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind("note-33333333")
        .bind("../../etc/passwd")
        .bind("nope")
        .bind("2026-09-02T09:00:00Z")
        .bind("2026-09-02T09:00:00Z")
        .execute(&pool)
        .await
        .expect("insert note");

        let summary =
            ExportConversationsUseCase::new(Arc::new(ExportRepository::new(Database::new(pool))))
                .execute(dir.path().to_path_buf(), ExportFormat::Markdown)
                .await
                .expect("export");

        let root = PathBuf::from(&summary.output_dir);
        let entries: Vec<_> = std::fs::read_dir(root.join("journal"))
            .expect("journal dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);

        let written = entries[0].path();
        assert!(
            written.starts_with(&root),
            "export escaped its directory: {}",
            written.display()
        );
        assert_eq!(
            written.file_name().and_then(|n| n.to_str()),
            Some("etc-passwd-note3333.md")
        );
        assert!(!dir.path().parent().unwrap().join("etc").exists());
    }

    #[tokio::test]
    async fn json_export_nests_messages_under_their_conversation() {
        let dir = tempdir().expect("tempdir");
        let summary = use_case(true)
            .await
            .execute(
                dir.path().to_path_buf(),
                ExportFormat::Json { pretty: true },
            )
            .await
            .expect("export");

        let path = PathBuf::from(&summary.output_dir).join("lattice-export.json");
        let raw = std::fs::read_to_string(path).expect("read json");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("parse json");

        let conversations = value["conversations"].as_array().expect("conversations");
        assert_eq!(conversations.len(), 1);
        let messages = conversations[0]["messages"].as_array().expect("messages");
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        assert!(messages[0].get("model").is_none());
        assert_eq!(messages[1]["model"]["origin"], "chat_override");
        assert_eq!(
            conversations[0]["modelChoice"],
            serde_json::json!({"kind": "explicit", "model": {"kind": "ollama", "model": "llama3.2"}})
        );
        assert_eq!(value["journalPages"].as_array().expect("notes").len(), 1);
    }

    #[tokio::test]
    async fn json_export_refuses_a_conversation_whose_model_choice_is_unreadable() {
        let dir = tempdir().expect("tempdir");
        let pool = seeded_pool(false).await;
        sqlx::query(
            "INSERT INTO conversations (id, title, model_choice, created_at, updated_at) VALUES ('conv-bad', 'Bad', 'local:x', '2026-09-01T10:00:00Z', '2026-09-01T10:00:00Z')",
        )
        .execute(&pool)
        .await
        .expect("insert conversation");

        let error =
            ExportConversationsUseCase::new(Arc::new(ExportRepository::new(Database::new(pool))))
                .execute(
                    dir.path().to_path_buf(),
                    ExportFormat::Json { pretty: false },
                )
                .await
                .unwrap_err();

        assert!(
            matches!(&error, AppError::Database(message) if message.contains("conversation conv-bad has an unreadable model_choice")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn export_of_an_empty_vault_writes_the_directory_and_reports_zero() {
        let dir = tempdir().expect("tempdir");
        let summary = use_case(false)
            .await
            .execute(dir.path().to_path_buf(), ExportFormat::Markdown)
            .await
            .expect("export");

        assert_eq!(summary.count(), 0);
        assert!(PathBuf::from(&summary.output_dir).is_dir());
    }

    #[tokio::test]
    async fn markdown_export_links_and_copies_the_pictures_an_answer_shows() {
        let pool = seeded_pool(true).await;
        sqlx::query("UPDATE conversation_messages SET content = ? WHERE id = 'm2'")
            .bind("Here:\n![A heron](img-1)\nDone.")
            .execute(&pool)
            .await
            .expect("update message");
        let id = "0123456789abcdef0123456789abcdef";
        sqlx::query(
            "INSERT INTO chat_images (id, message_id, ref, ext, source_url, source_title, license) \
             VALUES (?, 'm2', 'img-1', 'png', 'https://commons.wikimedia.org/wiki/File:Heron.png', \
             'File:Heron.png', 'CC BY-SA 4.0')",
        )
        .bind(id)
        .execute(&pool)
        .await
        .expect("insert image");
        let store = tempdir().expect("store");
        std::fs::write(store.path().join(format!("{id}.png")), b"png bytes").expect("image");

        let dir = tempdir().expect("tempdir");
        let summary =
            ExportConversationsUseCase::new(Arc::new(ExportRepository::new(Database::new(pool))))
                .with_chat_images_root(store.path().to_path_buf())
                .execute(dir.path().to_path_buf(), ExportFormat::Markdown)
                .await
                .expect("export");

        let root = PathBuf::from(&summary.output_dir);
        let copied = std::fs::read(root.join("images").join(format!("{id}.png"))).expect("copied");
        assert_eq!(copied, b"png bytes");
        let file = std::fs::read_dir(root.join("conversations"))
            .expect("conversations dir")
            .filter_map(Result::ok)
            .next()
            .expect("one conversation");
        let body = std::fs::read_to_string(file.path()).expect("read");
        assert!(body.contains(&format!("![A heron](../images/{id}.png)\n")));
        assert!(body.contains(
            "*Source: File:Heron.png — https://commons.wikimedia.org/wiki/File:Heron.png (CC BY-SA 4.0)*\nDone."
        ));
        assert!(!body.contains("img-1"));
    }
}
