//! Pushing batched document operations with idempotent replay, optimistic
//! version-conflict detection, E2EE envelope persistence, monotonic watermark
//! updates, and transactional `LISTEN`/`NOTIFY` + outbox publication.

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    ChangeRow, ConflictRow, DELETE_HEAD_SQL, EnvelopeColumns, HeadVersionRow,
    PUSH_ADVISORY_LOCK_SQL, PgSyncRepository, conflict_row_to_info, envelope_from_columns,
    has_version_conflict, resolve_effective_base_version,
};
use crate::error::{AppError, AppResult};
use crate::sync::events::{SyncDeltaEvent, SyncHubEvent};
use crate::sync::repository::{DeviceRecord, PushBatchResult};
use crate::sync::types::{ConflictInfo, PushChange, SyncAction};

enum ReplayOutcome {
    Accepted(String),
    Conflict(ConflictInfo),
}

struct ConflictVersions {
    op_seq: i64,
    server_version: i64,
    effective_base_version: i64,
}

impl PgSyncRepository {
    pub(super) async fn push(
        &self,
        user_id: i64,
        device_id: Uuid,
        changes: Vec<PushChange>,
    ) -> AppResult<PushBatchResult> {
        let mut tx = self.pool.begin().await?;
        // Serialize a user's pushes before reading heads or allocating operation
        // sequences. FOR UPDATE cannot lock absent heads; this also prevents a
        // later sequence committing before an earlier push from the same user.
        // Different users remain independent. The transaction owns lock release.
        sqlx::query(PUSH_ADVISORY_LOCK_SQL)
            .bind(user_id.to_string())
            .execute(tx.as_mut())
            .await?;
        let device = Self::get_device_tx(&mut tx, user_id, device_id).await?;

        let mut accepted_paths = Vec::new();
        let mut conflicts = Vec::new();
        let initial_watermark = Self::high_watermark_tx(&mut tx, user_id).await?;
        let mut max_seq = initial_watermark;
        let mut newly_applied_count = 0usize;

        for change in changes {
            let effective_base_version =
                resolve_effective_base_version(&change.action, change.base_version)?;

            let inserted_seq =
                Self::insert_pending_op_tx(&mut tx, user_id, device.id, &change).await?;

            let Some(op_seq) = inserted_seq else {
                let (orig_seq, outcome) =
                    Self::replay_existing_op_tx(&mut tx, user_id, device.id, &change).await?;
                max_seq = max_seq.max(orig_seq);
                match outcome {
                    ReplayOutcome::Accepted(path) => accepted_paths.push(path),
                    ReplayOutcome::Conflict(conflict) => conflicts.push(conflict),
                }
                continue;
            };
            max_seq = max_seq.max(op_seq);

            let head = sqlx::query_as::<_, HeadVersionRow>(
                r#"
                SELECT version, deleted_at IS NOT NULL AS deleted
                FROM document_heads
                WHERE user_id = $1 AND path = $2
                FOR UPDATE
                "#,
            )
            .bind(user_id)
            .bind(&change.path)
            .fetch_optional(tx.as_mut())
            .await?;

            // A deleted document still counts its versions, but its path is free:
            // creating a document there overwrites nothing anybody can lose.
            let server_version = head.as_ref().map_or(0, |item| item.version);

            if has_version_conflict(&change.action, effective_base_version, head.as_ref()) {
                let conflict = Self::record_push_conflict_tx(
                    &mut tx,
                    user_id,
                    device.id,
                    &change,
                    ConflictVersions {
                        op_seq,
                        server_version,
                        effective_base_version,
                    },
                )
                .await?;
                conflicts.push(conflict);
                continue;
            }

            let applied_version =
                Self::apply_head_change_tx(&mut tx, user_id, device.id, &change).await?;
            Self::commit_applied_op_tx(&mut tx, user_id, &device, &change, op_seq, applied_version)
                .await?;
            accepted_paths.push(change.path);
            newly_applied_count = newly_applied_count.saturating_add(1);
        }

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        if max_seq > initial_watermark {
            Self::advance_high_watermark_tx(&mut tx, user_id, max_seq).await?;
        }

        if newly_applied_count > 0 {
            Self::notify_sync_event_tx(
                &mut tx,
                self.instance_id,
                SyncHubEvent::Delta(SyncDeltaEvent {
                    user_id,
                    device_id: device.device_uuid,
                    high_watermark_seq: max_seq,
                    op_count: newly_applied_count,
                    conflict_id: None,
                }),
            )
            .await?;
        }

        tx.commit().await?;

        Ok(PushBatchResult {
            accepted_paths,
            conflicts,
            high_watermark_seq: max_seq,
            newly_applied_count,
        })
    }

    async fn insert_pending_op_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: i64,
        change: &PushChange,
    ) -> AppResult<Option<i64>> {
        let env = EnvelopeColumns::from_option(change.envelope.as_ref());
        sqlx::query_scalar::<_, i64>(
            r#"
            INSERT INTO document_ops (
              op_id,
              user_id,
              device_id,
              client_op_id,
              action,
              path,
              title,
              content,
              content_hash,
              base_version,
              applied_version,
              ciphertext,
              nonce,
              key_epoch,
              aad_version,
              chunk_refs
            )
            VALUES ($1, $2, $3, $4, $5::sync_action, $6, $7, $8, $9, $10, NULL, $11, $12, $13, $14, $15)
            ON CONFLICT (user_id, device_id, client_op_id)
            DO NOTHING
            RETURNING seq
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(device_id)
        .bind(change.client_op_id)
        .bind(change.action.as_db_str())
        .bind(&change.path)
        .bind(&change.title)
        .bind(&change.content)
        .bind(&change.content_hash)
        .bind(change.base_version)
        .bind(env.ciphertext)
        .bind(env.nonce)
        .bind(env.key_epoch)
        .bind(env.aad_version)
        .bind(env.chunk_refs)
        .fetch_optional(tx.as_mut())
        .await
        .map_err(Into::into)
    }

    async fn replay_existing_op_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: i64,
        change: &PushChange,
    ) -> AppResult<(i64, ReplayOutcome)> {
        let original = sqlx::query_as::<_, ChangeRow>(
            "SELECT seq, client_op_id, action::text AS action, path, title, content,
                    content_hash, base_version, applied_version, created_at,
                    ciphertext, nonce, key_epoch, aad_version, chunk_refs
             FROM document_ops WHERE user_id=$1 AND device_id=$2 AND client_op_id=$3",
        )
        .bind(user_id)
        .bind(device_id)
        .bind(change.client_op_id)
        .fetch_one(tx.as_mut())
        .await?;

        let original_envelope = envelope_from_columns(
            original.ciphertext,
            original.nonce,
            original.key_epoch,
            original.aad_version,
            original.chunk_refs,
        )?;

        if original.action != change.action.as_db_str()
            || original.path != change.path
            || original.title != change.title
            || original.content != change.content
            || original.content_hash != change.content_hash
            || original.base_version != change.base_version
            || original_envelope != change.envelope
        {
            return Err(AppError::Conflict(
                "client_op_id was already used with a different payload".into(),
            ));
        }
        if original.applied_version.is_some() {
            return Ok((original.seq, ReplayOutcome::Accepted(original.path)));
        }
        // A rejected operation is durable too. Replaying it must
        // return its conflict, even if the document head has moved.
        let row = sqlx::query_as::<_, ConflictRow>(
            "SELECT id, path, server_version, incoming_base_version,
                    status::text AS status, created_at, resolved_at,
                    ciphertext, nonce, key_epoch, aad_version, chunk_refs
             FROM conflicts WHERE user_id=$1 AND server_op_seq=$2
               AND incoming_device_id=$3 AND incoming_client_op_id=$4",
        )
        .bind(user_id)
        .bind(original.seq)
        .bind(device_id)
        .bind(change.client_op_id)
        .fetch_one(tx.as_mut())
        .await?;
        Ok((
            original.seq,
            ReplayOutcome::Conflict(conflict_row_to_info(row)?),
        ))
    }

    async fn record_push_conflict_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: i64,
        change: &PushChange,
        versions: ConflictVersions,
    ) -> AppResult<ConflictInfo> {
        let env = EnvelopeColumns::from_option(change.envelope.as_ref());
        let conflict_row = sqlx::query_as::<_, ConflictRow>(
            r#"
            INSERT INTO conflicts (
              user_id,
              path,
              server_op_seq,
              incoming_device_id,
              incoming_client_op_id,
              server_version,
              incoming_base_version,
              status,
              ciphertext,
              nonce,
              key_epoch,
              aad_version,
              chunk_refs
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8, $9, $10, $11, $12)
            RETURNING
              id,
              path,
              server_version,
              incoming_base_version,
              status::text AS status,
              created_at,
              resolved_at,
              ciphertext,
              nonce,
              key_epoch,
              aad_version,
              chunk_refs
            "#,
        )
        .bind(user_id)
        .bind(&change.path)
        .bind(versions.op_seq)
        .bind(device_id)
        .bind(change.client_op_id)
        .bind(versions.server_version)
        .bind(versions.effective_base_version)
        .bind(env.ciphertext)
        .bind(env.nonce)
        .bind(env.key_epoch)
        .bind(env.aad_version)
        .bind(env.chunk_refs)
        .fetch_one(tx.as_mut())
        .await?;
        conflict_row_to_info(conflict_row)
    }

    async fn apply_head_change_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: i64,
        change: &PushChange,
    ) -> AppResult<i64> {
        let env = EnvelopeColumns::from_option(change.envelope.as_ref());
        match change.action {
            SyncAction::Delete => sqlx::query_scalar::<_, i64>(DELETE_HEAD_SQL)
                .bind(user_id)
                .bind(&change.path)
                .bind(device_id)
                .fetch_one(tx.as_mut())
                .await
                .map_err(Into::into),
            SyncAction::Create | SyncAction::Update => sqlx::query_scalar::<_, i64>(
                r#"
                INSERT INTO document_heads (
                  user_id,
                  path,
                  title,
                  content,
                  content_hash,
                  version,
                  last_modified_device_id,
                  updated_at,
                  deleted_at,
                  deleted_by_device_id,
                  ciphertext,
                  nonce,
                  key_epoch,
                  aad_version,
                  chunk_refs
                )
                VALUES ($1, $2, $3, $4, $5, 1, $6, now(), NULL, NULL, $7, $8, $9, $10, $11)
                ON CONFLICT (user_id, path)
                DO UPDATE SET
                  title = EXCLUDED.title,
                  content = EXCLUDED.content,
                  content_hash = EXCLUDED.content_hash,
                  ciphertext = EXCLUDED.ciphertext,
                  nonce = EXCLUDED.nonce,
                  key_epoch = EXCLUDED.key_epoch,
                  aad_version = EXCLUDED.aad_version,
                  chunk_refs = EXCLUDED.chunk_refs,
                  version = document_heads.version + 1,
                  last_modified_device_id = EXCLUDED.last_modified_device_id,
                  updated_at = now(),
                  deleted_at = NULL,
                  deleted_by_device_id = NULL
                RETURNING version
                "#,
            )
            .bind(user_id)
            .bind(&change.path)
            .bind(&change.title)
            .bind(&change.content)
            .bind(&change.content_hash)
            .bind(device_id)
            .bind(env.ciphertext)
            .bind(env.nonce)
            .bind(env.key_epoch)
            .bind(env.aad_version)
            .bind(env.chunk_refs)
            .fetch_one(tx.as_mut())
            .await
            .map_err(Into::into),
        }
    }

    async fn commit_applied_op_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device: &DeviceRecord,
        change: &PushChange,
        op_seq: i64,
        applied_version: i64,
    ) -> AppResult<()> {
        let _ = sqlx::query(
            r#"
            UPDATE document_ops
            SET applied_version = $1
            WHERE seq = $2
            "#,
        )
        .bind(applied_version)
        .bind(op_seq)
        .execute(tx.as_mut())
        .await?;

        let _ = sqlx::query(
            r#"
            INSERT INTO outbox (topic, key, payload)
            VALUES ($1, $2, $3)
            "#,
        )
        .bind("sync.document.changed")
        .bind(format!("{user_id}:{}", change.path))
        .bind(serde_json::json!({
            "user_id": user_id,
            "device_id": device.device_uuid,
            "path": change.path,
            "seq": op_seq,
            "action": change.action.as_db_str(),
            "applied_version": applied_version
        }))
        .execute(tx.as_mut())
        .await?;

        Ok(())
    }
}
