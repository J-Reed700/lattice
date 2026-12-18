//! SQLite tag persistence implementing `RepositoryPort<TagEntity>`, through
//! the `TagMapper` layer; DB models stay internal.

use crate::features::tags::persistence_mapper::{TagMapper, TagModel};
use lattice_core::application::ports::RepositoryPort;
use lattice_core::domain::entities::Tag as TagEntity;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::types::TagName;
use sqlx::{Row, SqliteConnection};

mod document_tags;
mod ports;

/// SQLite implementation of tag repository.
///
/// Handles persistence of tag metadata in SQLite database.
/// Uses TagMapper to convert between domain entities and database models.
///
/// # Thread Safety
///
/// This repository is thread-safe through SQLitePool's internal connection management.
#[derive(Debug, Clone)]
pub struct TagRepository {
    db: Database,
}

async fn tag_by_name(connection: &mut SqliteConnection, name: &str) -> Result<Option<TagEntity>> {
    let db_model = sqlx::query_as!(
        TagModel,
        r#"
            SELECT id as "id!", name as "name!", color as "color!", created_at as "created_at!", updated_at as "updated_at!"
            FROM tags
            WHERE LOWER(name) = LOWER(?)
            "#,
        name
    )
    .fetch_optional(connection)
    .await
    .map_err(|e| AppError::Database(format!("Failed to find tag by name: {}", e)))?;

    match db_model {
        Some(model) => Ok(Some(TagMapper::to_entity(&model)?)),
        None => Ok(None),
    }
}

impl TagRepository {
    /// Create a new tag repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Find tag by name (case-insensitive).
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    pub async fn find_by_name(&self, name: &str) -> Result<Option<TagEntity>> {
        let mut read = self
            .db
            .begin_read()
            .await
            .map_err(|e| AppError::Database(format!("Failed to find tag by name: {}", e)))?;
        let tag = tag_by_name(&mut read, name).await?;
        read.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to find tag by name: {}", e)))?;
        Ok(tag)
    }

    async fn get_or_create_in(
        tx: &mut WriteTx,
        name: &str,
        color: Option<&str>,
    ) -> Result<TagEntity> {
        if let Some(tag) = tag_by_name(tx, name).await? {
            return Ok(tag);
        }

        let tag_name = TagName::new(name.to_string())
            .map_err(|e| AppError::InvalidData(format!("Invalid tag name: {}", e)))?;
        let tag_color = color.unwrap_or("#6366f1");
        let entity = TagEntity::new(tag_name, tag_color.to_string());

        Self::save_in(tx, &entity).await?;

        Ok(entity)
    }

    /// Get or create a tag by name (case-insensitive) atomically in one write unit.
    ///
    /// If a tag with the given name exists, it is returned. Otherwise, a new
    /// tag is created with the provided name and color.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    /// - `AppError::InvalidData` if name validation fails
    pub async fn get_or_create(&self, name: &str, color: Option<&str>) -> Result<TagEntity> {
        let mut tx = self.db.begin_write().await?;
        let entity = Self::get_or_create_in(&mut tx, name, color).await?;
        tx.commit().await?;
        Ok(entity)
    }

    /// Get all tags with document counts.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    pub async fn get_all_with_counts(&self) -> Result<Vec<(TagEntity, i64)>> {
        let mut read = self.db.begin_read().await?;
        let rows = sqlx::query(
            r#"
            SELECT
                t.id,
                t.name,
                t.color,
                t.created_at,
                t.updated_at,
                COUNT(dt.document_id) as document_count
            FROM tags t
            LEFT JOIN document_tags dt ON t.id = dt.tag_id
            GROUP BY t.id
            ORDER BY t.name ASC
            "#,
        )
        .fetch_all(&mut *read)
        .await
        .map_err(|e| AppError::Database(format!("Failed to get tags with counts: {}", e)))?;
        read.commit().await?;

        let mut result = Vec::new();
        for row in rows {
            let model = TagModel {
                id: row.get("id"),
                name: row.get("name"),
                color: row.get("color"),
                created_at: row.get("created_at"),
                updated_at: row.get("updated_at"),
            };
            let document_count: i64 = row.get("document_count");
            let entity = TagMapper::to_entity(&model)?;
            result.push((entity, document_count));
        }

        Ok(result)
    }

    /// Update tag (name and/or color) atomically in one write unit.
    ///
    /// # Errors
    ///
    /// - `AppError::NotFound` if tag doesn't exist
    /// - `AppError::Database` if update fails
    /// - `AppError::InvalidData` if name is invalid
    pub async fn update(
        &self,
        tag_id: &str,
        name: Option<&str>,
        color: Option<&str>,
    ) -> Result<TagEntity> {
        let mut tx = self.db.begin_write().await?;
        let mut tag = Self::find_by_id_in(&mut tx, tag_id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Tag with id {} not found", tag_id)))?;

        if let Some(new_name) = name {
            let tag_name = TagName::new(new_name.to_string())
                .map_err(|e| AppError::InvalidData(format!("Invalid tag name: {}", e)))?;
            tag = tag.with_name(tag_name);
        }

        if let Some(new_color) = color {
            tag = tag.with_color(new_color.to_string());
        }

        Self::save_in(&mut tx, &tag).await?;
        tx.commit().await?;

        Ok(tag)
    }

    /// Get or create tags in batch atomically in one write unit.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if operations fail
    /// - `AppError::InvalidData` if any tag name is invalid
    pub async fn get_or_create_batch(&self, tag_names: Vec<String>) -> Result<Vec<TagEntity>> {
        if tag_names.is_empty() {
            return Ok(Vec::new());
        }

        let mut tx = self.db.begin_write().await?;
        let mut tags = Vec::with_capacity(tag_names.len());
        for name in tag_names {
            let tag = Self::get_or_create_in(&mut tx, &name, None).await?;
            tags.push(tag);
        }
        tx.commit().await?;
        Ok(tags)
    }

    /// Create a new tag (used by tag service).
    ///
    /// Creates tag and returns it on success. If tag with same name exists,
    /// updates its color and returns the updated tag.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if creation fails
    /// - `AppError::InvalidData` if name validation fails
    pub async fn create(&self, name: &str, color: Option<&str>) -> Result<TagEntity> {
        let tag_name = TagName::new(name.to_string())
            .map_err(|e| AppError::InvalidData(format!("Invalid tag name: {}", e)))?;
        let tag_color = color.unwrap_or("#6366f1");
        let entity = TagEntity::new(tag_name, tag_color.to_string());

        let now = chrono::Utc::now().to_rfc3339();

        // Store values to avoid E0716 temporary value dropped errors
        let id = entity.id();
        let name = entity.name();
        let color = entity.color();
        let id_str = id.as_str();
        let name_str = name.as_str();

        let mut tx = self
            .db
            .begin_write()
            .await
            .map_err(|e| AppError::Database(format!("Failed to begin transaction: {}", e)))?;
        sqlx::query!(
            r#"
            INSERT INTO tags (id, name, color, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT (name) DO UPDATE
            SET color = excluded.color, updated_at = excluded.updated_at
            "#,
            id_str,
            name_str,
            color,
            now,
            now
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| AppError::Database(format!("Failed to create tag: {}", e)))?;
        let tag = tag_by_name(&mut tx, name.as_ref())
            .await?
            .ok_or_else(|| AppError::Database("Tag creation failed".into()))?;
        tx.commit()
            .await
            .map_err(|e| AppError::Database(format!("Failed to commit transaction: {}", e)))?;
        Ok(tag)
    }

    /// Get all tags ordered by name (alias for find_all).
    ///
    /// This method exists for API compatibility with tag service.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if query fails
    pub async fn get_all(&self) -> Result<Vec<TagEntity>> {
        self.find_all().await
    }

    /// Delete a tag by ID (wrapper for RepositoryPort::delete).
    ///
    /// This method exists for API compatibility with tag service.
    ///
    /// # Errors
    ///
    /// - `AppError::Database` if deletion fails
    pub async fn delete(&self, id: &str) -> Result<()> {
        use lattice_core::application::ports::RepositoryPort;
        RepositoryPort::delete(self, id).await
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod replacement_tests;
