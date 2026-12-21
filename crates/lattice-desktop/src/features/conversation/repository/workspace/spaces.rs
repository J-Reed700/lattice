use super::*;
use crate::features::conversation::repository::space_rows::ConversationSpaceRow;
use sqlx::SqliteConnection;

fn preferences_declares_journal(raw: Option<&str>) -> bool {
    let Some(raw_json) = raw else {
        return false;
    };

    if raw_json.trim().is_empty() {
        return false;
    }

    let parsed: Result<Value, _> = serde_json::from_str(raw_json);
    let Ok(value) = parsed else {
        return false;
    };

    let kind = value
        .get("spaceType")
        .and_then(Value::as_str)
        .or_else(|| value.get("space_type").and_then(Value::as_str))
        .unwrap_or("standard");

    kind.eq_ignore_ascii_case("journal")
}

fn validate_space_preferences_not_journal(
    raw: Option<&str>,
    context: &str,
) -> Result<(), AppError> {
    if preferences_declares_journal(raw) {
        return Err(AppError::InvalidInput(format!(
            "{} cannot declare `spaceType=journal`; journals are a separate entity",
            context
        )));
    }
    Ok(())
}

pub(super) async fn ensure_standard_space(
    connection: &mut SqliteConnection,
    space_id: &str,
) -> Result<(), AppError> {
    let exists =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversation_spaces WHERE id = ?")
            .bind(space_id)
            .fetch_one(connection)
            .await
            .map_err(|e| AppError::Database(format!("Failed to verify space: {}", e)))?;

    if exists == 0 {
        return Err(AppError::NotFound(format!("Space not found: {}", space_id)));
    }

    Ok(())
}

impl ConversationRepository {
    pub async fn list_conversation_spaces(&self) -> Result<Vec<ConversationSpaceDto>, AppError> {
        let mut read = self.db.begin_read().await?;
        let spaces = sqlx::query_as::<_, ConversationSpaceRow>(
            r#"
        SELECT
            id, name, description, icon, accent_color, space_prompt,
            tool_preferences_json, is_archived, sort_order, created_at, updated_at
        FROM conversation_spaces
        ORDER BY is_archived ASC, sort_order ASC, updated_at DESC
        "#,
        )
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to list spaces: {}", e)))?;
        read.commit().await?;

        Ok(spaces.into_iter().map(Into::into).collect())
    }

    pub async fn update_conversation_space(
        &self,
        request: UpdateConversationSpaceRequestDto,
    ) -> Result<ConversationSpaceDto, AppError> {
        validate_space_preferences_not_journal(
            request.tool_preferences_json.as_deref(),
            "Conversation space",
        )?;

        let now = Utc::now().to_rfc3339();
        let is_archived: Option<i64> = request.is_archived.map(|v| if v { 1 } else { 0 });

        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        let result = sqlx::query(
            r#"
        UPDATE conversation_spaces
        SET
            name = COALESCE(?, name),
            description = CASE WHEN ? != 0 THEN NULL ELSE COALESCE(?, description) END,
            icon = CASE WHEN ? != 0 THEN NULL ELSE COALESCE(?, icon) END,
            accent_color = CASE WHEN ? != 0 THEN NULL ELSE COALESCE(?, accent_color) END,
            space_prompt = CASE WHEN ? != 0 THEN NULL ELSE COALESCE(?, space_prompt) END,
            tool_preferences_json = COALESCE(?, tool_preferences_json),
            is_archived = COALESCE(?, is_archived),
            sort_order = COALESCE(?, sort_order),
            updated_at = ?
        WHERE id = ?
        "#,
        )
        .bind(request.name)
        .bind(i64::from(request.clear_description))
        .bind(request.description)
        .bind(i64::from(request.clear_icon))
        .bind(request.icon)
        .bind(i64::from(request.clear_accent_color))
        .bind(request.accent_color)
        .bind(i64::from(request.clear_space_prompt))
        .bind(request.space_prompt)
        .bind(request.tool_preferences_json)
        .bind(is_archived)
        .bind(request.sort_order)
        .bind(&now)
        .bind(&request.space_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to update space: {}", e)))?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Space not found: {}",
                request.space_id
            )));
        }

        let updated = sqlx::query_as::<_, ConversationSpaceRow>(
            r#"
        SELECT
            id, name, description, icon, accent_color, space_prompt,
            tool_preferences_json, is_archived, sort_order, created_at, updated_at
        FROM conversation_spaces
        WHERE id = ?
        "#,
        )
        .bind(&request.space_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to fetch updated space: {}", e)))?;

        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(updated.into())
    }

    pub async fn archive_conversation_space(
        &self,
        request: ArchiveConversationSpaceRequestDto,
    ) -> Result<RenameConversationResponseDto, AppError> {
        if request.space_id == DEFAULT_SPACE_ID && request.archived {
            return Err(AppError::InvalidInput(
                "The default space cannot be archived".to_string(),
            ));
        }

        let now = Utc::now().to_rfc3339();
        let archived = if request.archived { 1 } else { 0 };

        let mut tx = self.db.begin_write().await?;
        let result = sqlx::query(
            r#"
        UPDATE conversation_spaces
        SET is_archived = ?, updated_at = ?
        WHERE id = ?
        "#,
        )
        .bind(archived)
        .bind(&now)
        .bind(&request.space_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to archive space: {}", e)))?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!(
                "Space not found: {}",
                request.space_id
            )));
        }

        tx.commit().await?;

        Ok(RenameConversationResponseDto {
            status: "success".to_string(),
        })
    }

    pub async fn move_conversation_to_space(
        &self,
        request: MoveConversationToSpaceRequestDto,
    ) -> Result<RenameConversationResponseDto, AppError> {
        super::super::conversations::reject_internal_library_snapshots(&request.conversation_id)?;
        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        ensure_standard_space(&mut tx, &request.space_id).await?;

        let _current_space_id = sqlx::query_scalar::<_, String>(
            "SELECT space_id FROM conversations WHERE id = ? LIMIT 1",
        )
        .bind(&request.conversation_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            AppError::Database(format!(
                "Failed to resolve current conversation space: {}",
                e
            ))
        })?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "Conversation not found: {}",
                request.conversation_id
            ))
        })?;

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            r#"
        UPDATE conversations
        SET space_id = ?, updated_at = ?
        WHERE id = ?
        "#,
        )
        .bind(&request.space_id)
        .bind(&now)
        .bind(&request.conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to move conversation: {}", e)))?;

        // Only the conversation moves. Filing the documents it once cited into
        // the destination as well made every other chat there search them too:
        // moving one chat out of a patent space put the patent library in front
        // of the whole space it landed in. What a space holds is decided by
        // filing documents, never as a side effect of moving a chat.

        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;

        Ok(RenameConversationResponseDto {
            status: "success".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversation::space_repository::ConversationSpaceRepository;
    use crate::infrastructure::persistence::database::initialize_database;
    use lattice_core::shared::persistence::Database;
    use lattice_core::shared::testing::sqlite::file_options;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn setup_repo() -> (tempfile::TempDir, Database, ConversationRepository) {
        let dir = tempfile::tempdir().unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(file_options(dir.path().join("spaces.db")))
            .await
            .unwrap();
        let db = Database::new(pool);
        initialize_database(&db).await.unwrap();
        let repo = ConversationRepository::new(db.clone());
        (dir, db, repo)
    }

    #[tokio::test]
    async fn update_conversation_space_clears_explicitly_cleared_fields_and_preserves_coalesced_columns(
    ) {
        let (_dir, db, repo) = setup_repo().await;
        let spaces = ConversationSpaceRepository::new(db);
        let created = spaces
            .create(CreateConversationSpaceRequestDto {
                name: "Botany".into(),
                description: Some("Plants and fungi".into()),
                icon: Some("🌿".into()),
                accent_color: Some("#3a7".into()),
                space_prompt: Some("Cite field guides.".into()),
                tool_preferences_json: Some("{\"knowledgeBase\":true}".into()),
            })
            .await
            .unwrap();

        // Set non-default is_archived and sort_order so we can prove COALESCE preserves them.
        let seeded = repo
            .update_conversation_space(UpdateConversationSpaceRequestDto {
                space_id: created.id.clone(),
                name: None,
                description: None,
                icon: None,
                accent_color: None,
                space_prompt: None,
                tool_preferences_json: None,
                is_archived: Some(true),
                sort_order: Some(7),
                clear_description: false,
                clear_icon: false,
                clear_accent_color: false,
                clear_space_prompt: false,
            })
            .await
            .unwrap();
        assert_eq!(seeded.description.as_deref(), Some("Plants and fungi"));
        assert_eq!(seeded.icon.as_deref(), Some("🌿"));
        assert_eq!(seeded.accent_color.as_deref(), Some("#3a7"));
        assert_eq!(seeded.space_prompt.as_deref(), Some("Cite field guides."));
        assert!(seeded.is_archived);
        assert_eq!(seeded.sort_order, 7);

        // Clear all four clearable fields while leaving is_archived and sort_order as None.
        let cleared = repo
            .update_conversation_space(UpdateConversationSpaceRequestDto {
                space_id: created.id.clone(),
                name: Some("Botany".into()),
                description: None,
                icon: None,
                accent_color: None,
                space_prompt: None,
                tool_preferences_json: None,
                is_archived: None,
                sort_order: None,
                clear_description: true,
                clear_icon: true,
                clear_accent_color: true,
                clear_space_prompt: true,
            })
            .await
            .unwrap();
        assert_eq!(cleared.name, "Botany");
        assert_eq!(cleared.description, None);
        assert_eq!(cleared.icon, None);
        assert_eq!(cleared.accent_color, None);
        assert_eq!(cleared.space_prompt, None);
        assert_eq!(
            cleared.tool_preferences_json.as_deref(),
            Some("{\"knowledgeBase\":true}")
        );
        assert!(cleared.is_archived);
        assert_eq!(cleared.sort_order, 7);

        // Verify persisted state on refetch.
        let listed = repo.list_conversation_spaces().await.unwrap();
        let persisted = listed.iter().find(|s| s.id == created.id).unwrap();
        assert_eq!(persisted.description, None);
        assert_eq!(persisted.icon, None);
        assert_eq!(persisted.accent_color, None);
        assert_eq!(persisted.space_prompt, None);
        assert!(persisted.is_archived);
        assert_eq!(persisted.sort_order, 7);
    }

    #[test]
    fn update_space_dto_defaults_clear_flags_to_false_when_omitted() {
        let dto: UpdateConversationSpaceRequestDto = serde_json::from_value(serde_json::json!({
            "spaceId": "space-1",
            "name": "Renamed",
            "description": null,
            "icon": null,
            "accentColor": null,
            "spacePrompt": null,
            "toolPreferencesJson": null,
            "isArchived": null,
            "sortOrder": null
        }))
        .unwrap();
        assert!(!dto.clear_description);
        assert!(!dto.clear_icon);
        assert!(!dto.clear_accent_color);
        assert!(!dto.clear_space_prompt);
    }
}
