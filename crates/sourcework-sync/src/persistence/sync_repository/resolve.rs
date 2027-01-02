//! Resolving a conflict: the reviewed head, the document it becomes, and the
//! operation other devices pull.

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    DELETE_HEAD_SQL, EnvelopeColumns, PUSH_ADVISORY_LOCK_SQL, PgSyncRepository,
    envelope_from_columns,
};
use crate::error::{AppError, AppResult};
use crate::sync::crypto::sha256_hex;
use crate::sync::events::{SyncDeltaEvent, SyncHubEvent};
use crate::sync::repository::{DeviceRecord, ResolveConflictParams};
use crate::sync::types::{ConflictResolution, E2eeEnvelope, SyncAction};

/// Locks the target conflict row for exclusive status transition and
/// propagation to `document_heads`, `document_ops`, and `outbox`.
const LOCK_CONFLICT_FOR_RESOLVE_SQL: &str = r#"
SELECT
  path,
  server_version,
  server_op_seq,
  incoming_device_id,
  incoming_client_op_id,
  status::text AS status
FROM conflicts
WHERE user_id = $1 AND id = $2
FOR UPDATE
"#;

/// Marks a pending conflict as resolved. Enforces `AND status = 'pending'` so
/// a conflict cannot be resolved twice or overwritten after resolution.
/// Updates E2EE envelope columns atomically as a unit when `$3` (`ciphertext`)
/// is supplied so a merge with `chunk_refs: None` clears stale `chunk_refs`.
const RESOLVE_CONFLICT_UPDATE_SQL: &str = r#"
UPDATE conflicts
SET
  status = $1::conflict_status,
  resolution_content = $2,
  ciphertext = COALESCE($3, ciphertext),
  nonce = COALESCE($4, nonce),
  key_epoch = COALESCE($5, key_epoch),
  aad_version = COALESCE($6, aad_version),
  chunk_refs = CASE WHEN $3 IS NOT NULL THEN $7 ELSE chunk_refs END,
  resolved_at = now()
WHERE user_id = $8 AND id = $9 AND status = 'pending'
"#;

/// Appends a new applied operation row into `document_ops` when a conflict
/// resolution (`resolved_local` or `resolved_merge`) updates `document_heads`.
/// Preserves the original rejected `document_ops` row (`applied_version IS NULL`)
/// so idempotent replay still finds the original conflict while every other
/// device pulls the resolving change in monotonic `seq` order.
const INSERT_RESOLVED_OP_SQL: &str = r#"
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
VALUES ($1, $2, $3, $4, $5::sync_action, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
RETURNING seq
"#;

#[derive(sqlx::FromRow)]
struct HeadSnapshotRow {
    version: i64,
    title: Option<String>,
}

#[derive(sqlx::FromRow)]
struct LockedConflictRow {
    path: String,
    server_version: Option<i64>,
    server_op_seq: Option<i64>,
    incoming_device_id: Option<i64>,
    incoming_client_op_id: Option<Uuid>,
    status: String,
}

#[derive(sqlx::FromRow)]
struct ConflictingOpPayloadRow {
    action: String,
    title: Option<String>,
    content: Option<String>,
    content_hash: Option<String>,
    ciphertext: Option<Vec<u8>>,
    nonce: Option<Vec<u8>>,
    key_epoch: Option<i32>,
    aad_version: Option<i16>,
    chunk_refs: Option<sqlx::types::Json<Vec<String>>>,
}

enum ValidatedMergePayload {
    Plaintext(String),
    Encrypted(E2eeEnvelope),
}

struct ResolveContext<'a> {
    user_id: i64,
    device: &'a DeviceRecord,
    conflict_id: i64,
    conflict: &'a LockedConflictRow,
    head_version: Option<i64>,
}

struct ResolvedChangePayload<'a> {
    origin_instance_id: Uuid,
    user_id: i64,
    device_id: i64,
    device_uuid: Uuid,
    conflict_id: i64,
    path: &'a str,
    action: SyncAction,
    title: Option<&'a str>,
    content: Option<&'a str>,
    content_hash: Option<&'a str>,
    envelope: Option<&'a E2eeEnvelope>,
    prev_version: i64,
    applied_version: i64,
}

impl PgSyncRepository {
    pub(super) async fn resolve(&self, params: ResolveConflictParams) -> AppResult<Option<i64>> {
        let validated_merge = match params.resolution {
            ConflictResolution::ResolvedMerge => {
                let plaintext = params
                    .merged_content
                    .filter(|value| !value.trim().is_empty());
                match (plaintext, params.merged_envelope) {
                    (Some(_), Some(_)) => {
                        return Err(AppError::Validation(
                            "merged_content and merged_envelope are mutually exclusive".to_string(),
                        ));
                    }
                    (Some(content), None) => Some(ValidatedMergePayload::Plaintext(content)),
                    (None, Some(envelope)) => {
                        envelope.validate()?;
                        Some(ValidatedMergePayload::Encrypted(envelope))
                    }
                    (None, None) => {
                        return Err(AppError::Validation(
                            "merged_content or merged_envelope is required for resolved_merge"
                                .to_string(),
                        ));
                    }
                }
            }
            ConflictResolution::ResolvedLocal | ConflictResolution::ResolvedRemote => None,
        };

        let mut tx = self.pool.begin().await?;
        // Serialize conflict resolution with pushes for the same user so head
        // versions and `document_ops.seq` remain strictly ordered.
        sqlx::query(PUSH_ADVISORY_LOCK_SQL)
            .bind(params.user_id.to_string())
            .execute(tx.as_mut())
            .await?;

        let device = Self::get_device_tx(&mut tx, params.user_id, params.device_id).await?;
        let (resolution_text, resolution_envelope) = match &validated_merge {
            Some(ValidatedMergePayload::Plaintext(text)) => (Some(text.as_str()), None),
            Some(ValidatedMergePayload::Encrypted(envelope)) => (None, Some(envelope)),
            None => (None, None),
        };
        let conflict = Self::lock_and_mark_conflict_resolved(
            &mut tx,
            params.user_id,
            params.conflict_id,
            params.resolution,
            resolution_text,
            resolution_envelope,
        )
        .await?;

        let resolve_ctx = ResolveContext {
            user_id: params.user_id,
            device: &device,
            conflict_id: params.conflict_id,
            conflict: &conflict,
            head_version: params.head_version,
        };

        let committed_seq = match params.resolution {
            ConflictResolution::ResolvedRemote => {
                // Server head already holds the authoritative remote version;
                // no head mutation, new op, or outbox event is needed.
                None
            }
            ConflictResolution::ResolvedLocal => {
                Some(self.apply_resolved_local(&mut tx, &resolve_ctx).await?)
            }
            ConflictResolution::ResolvedMerge => {
                let merge_payload = validated_merge.ok_or_else(|| {
                    AppError::Validation(
                        "merged_content or merged_envelope is required for resolved_merge"
                            .to_string(),
                    )
                })?;
                Some(
                    self.apply_resolved_merge(&mut tx, &resolve_ctx, &merge_payload)
                        .await?,
                )
            }
        };

        let _ = sqlx::query(
            r#"
            UPDATE devices
            SET last_seen_at = now()
            WHERE user_id = $1 AND id = $2
            "#,
        )
        .bind(params.user_id)
        .bind(device.id)
        .execute(tx.as_mut())
        .await?;

        tx.commit().await?;

        Ok(committed_seq)
    }

    async fn lock_and_mark_conflict_resolved(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        conflict_id: i64,
        resolution: ConflictResolution,
        merged_content: Option<&str>,
        merged_envelope: Option<&E2eeEnvelope>,
    ) -> AppResult<LockedConflictRow> {
        let conflict = sqlx::query_as::<_, LockedConflictRow>(LOCK_CONFLICT_FOR_RESOLVE_SQL)
            .bind(user_id)
            .bind(conflict_id)
            .fetch_optional(tx.as_mut())
            .await?
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "conflict {conflict_id} not found for user {user_id}"
                ))
            })?;

        if conflict.status != "pending" {
            return Err(AppError::Conflict(format!(
                "conflict {conflict_id} is already resolved ({})",
                conflict.status
            )));
        }

        let env = EnvelopeColumns::from_option(merged_envelope);
        let updated = sqlx::query(RESOLVE_CONFLICT_UPDATE_SQL)
            .bind(resolution.as_db_str())
            .bind(merged_content)
            .bind(env.ciphertext)
            .bind(env.nonce)
            .bind(env.key_epoch)
            .bind(env.aad_version)
            .bind(env.chunk_refs)
            .bind(user_id)
            .bind(conflict_id)
            .execute(tx.as_mut())
            .await?;

        if updated.rows_affected() == 0 {
            return Err(AppError::Conflict(format!(
                "conflict {conflict_id} is no longer pending"
            )));
        }

        Ok(conflict)
    }

    async fn load_conflicting_op(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        conflict_id: i64,
        conflict: &LockedConflictRow,
    ) -> AppResult<ConflictingOpPayloadRow> {
        let incoming = if let Some(op_seq) = conflict.server_op_seq {
            sqlx::query_as::<_, ConflictingOpPayloadRow>(
                r#"
                SELECT
                  action::text AS action,
                  title,
                  content,
                  content_hash,
                  ciphertext,
                  nonce,
                  key_epoch,
                  aad_version,
                  chunk_refs
                FROM document_ops
                WHERE user_id = $1 AND seq = $2
                "#,
            )
            .bind(user_id)
            .bind(op_seq)
            .fetch_optional(tx.as_mut())
            .await?
        } else if let (Some(incoming_device_id), Some(incoming_client_op_id)) =
            (conflict.incoming_device_id, conflict.incoming_client_op_id)
        {
            sqlx::query_as::<_, ConflictingOpPayloadRow>(
                r#"
                SELECT
                  action::text AS action,
                  title,
                  content,
                  content_hash,
                  ciphertext,
                  nonce,
                  key_epoch,
                  aad_version,
                  chunk_refs
                FROM document_ops
                WHERE user_id = $1 AND device_id = $2 AND client_op_id = $3
                "#,
            )
            .bind(user_id)
            .bind(incoming_device_id)
            .bind(incoming_client_op_id)
            .fetch_optional(tx.as_mut())
            .await?
        } else {
            None
        };
        incoming.ok_or_else(|| {
            AppError::Conflict(format!(
                "conflicting operation for conflict {conflict_id} is no longer available"
            ))
        })
    }

    async fn apply_resolved_local(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ctx: &ResolveContext<'_>,
    ) -> AppResult<i64> {
        let incoming_op =
            Self::load_conflicting_op(tx, ctx.user_id, ctx.conflict_id, ctx.conflict).await?;
        let incoming_action = SyncAction::from_db(&incoming_op.action).ok_or_else(|| {
            AppError::Internal(format!("unknown sync action {}", incoming_op.action))
        })?;
        let incoming_envelope = envelope_from_columns(
            incoming_op.ciphertext,
            incoming_op.nonce,
            incoming_op.key_epoch,
            incoming_op.aad_version,
            incoming_op.chunk_refs,
        )?;

        let head = Self::lock_reviewed_head(tx, ctx).await?;
        let prev_version = head.as_ref().map(|item| item.version).unwrap_or(0);

        let (applied_version, op_action, op_title, op_content, op_hash, op_envelope) =
            match incoming_action {
                SyncAction::Delete => {
                    let version = sqlx::query_scalar::<_, i64>(DELETE_HEAD_SQL)
                        .bind(ctx.user_id)
                        .bind(&ctx.conflict.path)
                        .bind(ctx.device.id)
                        .fetch_one(tx.as_mut())
                        .await?;
                    (version, SyncAction::Delete, None, None, None, None)
                }
                SyncAction::Create | SyncAction::Update => {
                    let env = EnvelopeColumns::from_option(incoming_envelope.as_ref());
                    let version = sqlx::query_scalar::<_, i64>(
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
                    .bind(ctx.user_id)
                    .bind(&ctx.conflict.path)
                    .bind(&incoming_op.title)
                    .bind(&incoming_op.content)
                    .bind(&incoming_op.content_hash)
                    .bind(ctx.device.id)
                    .bind(env.ciphertext)
                    .bind(env.nonce)
                    .bind(env.key_epoch)
                    .bind(env.aad_version)
                    .bind(env.chunk_refs)
                    .fetch_one(tx.as_mut())
                    .await?;
                    let action = if prev_version > 0 {
                        SyncAction::Update
                    } else {
                        SyncAction::Create
                    };
                    (
                        version,
                        action,
                        incoming_op.title,
                        incoming_op.content,
                        incoming_op.content_hash,
                        incoming_envelope,
                    )
                }
            };

        Self::record_resolved_op_and_outbox(
            tx,
            ResolvedChangePayload {
                origin_instance_id: self.instance_id,
                user_id: ctx.user_id,
                device_id: ctx.device.id,
                device_uuid: ctx.device.device_uuid,
                conflict_id: ctx.conflict_id,
                path: &ctx.conflict.path,
                action: op_action,
                title: op_title.as_deref(),
                content: op_content.as_deref(),
                content_hash: op_hash.as_deref(),
                envelope: op_envelope.as_ref(),
                prev_version,
                applied_version,
            },
        )
        .await
    }

    async fn apply_resolved_merge(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        ctx: &ResolveContext<'_>,
        merge_payload: &ValidatedMergePayload,
    ) -> AppResult<i64> {
        let head = Self::lock_reviewed_head(tx, ctx).await?;
        let prev_version = head.as_ref().map(|item| item.version).unwrap_or(0);

        let (effective_title, merged_text, merged_hash, merged_envelope) = match merge_payload {
            ValidatedMergePayload::Plaintext(text) => {
                let mut title = head.and_then(|item| item.title);
                if title.is_none()
                    && let Some(op_seq) = ctx.conflict.server_op_seq
                {
                    title = sqlx::query_scalar::<_, Option<String>>(
                        "SELECT title FROM document_ops WHERE user_id = $1 AND seq = $2",
                    )
                    .bind(ctx.user_id)
                    .bind(op_seq)
                    .fetch_optional(tx.as_mut())
                    .await?
                    .flatten();
                }
                let hash = sha256_hex(text.as_bytes());
                (title, Some(text.as_str()), hash, None)
            }
            ValidatedMergePayload::Encrypted(envelope) => {
                let hash = sha256_hex(&envelope.ciphertext);
                (None, None, hash, Some(envelope))
            }
        };

        let env = EnvelopeColumns::from_option(merged_envelope);
        let applied_version = sqlx::query_scalar::<_, i64>(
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
              title = CASE
                WHEN EXCLUDED.ciphertext IS NOT NULL THEN NULL
                ELSE COALESCE(EXCLUDED.title, document_heads.title)
              END,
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
        .bind(ctx.user_id)
        .bind(&ctx.conflict.path)
        .bind(&effective_title)
        .bind(merged_text)
        .bind(&merged_hash)
        .bind(ctx.device.id)
        .bind(env.ciphertext)
        .bind(env.nonce)
        .bind(env.key_epoch)
        .bind(env.aad_version)
        .bind(env.chunk_refs)
        .fetch_one(tx.as_mut())
        .await?;

        let op_action = if prev_version > 0 {
            SyncAction::Update
        } else {
            SyncAction::Create
        };

        Self::record_resolved_op_and_outbox(
            tx,
            ResolvedChangePayload {
                origin_instance_id: self.instance_id,
                user_id: ctx.user_id,
                device_id: ctx.device.id,
                device_uuid: ctx.device.device_uuid,
                conflict_id: ctx.conflict_id,
                path: &ctx.conflict.path,
                action: op_action,
                title: effective_title.as_deref(),
                content: merged_text,
                content_hash: Some(&merged_hash),
                envelope: merged_envelope,
                prev_version,
                applied_version,
            },
        )
        .await
    }

    async fn record_resolved_op_and_outbox(
        tx: &mut Transaction<'_, Postgres>,
        payload: ResolvedChangePayload<'_>,
    ) -> AppResult<i64> {
        let env = EnvelopeColumns::from_option(payload.envelope);
        let op_seq = sqlx::query_scalar::<_, i64>(INSERT_RESOLVED_OP_SQL)
            .bind(Uuid::now_v7())
            .bind(payload.user_id)
            .bind(payload.device_id)
            .bind(Uuid::now_v7())
            .bind(payload.action.as_db_str())
            .bind(payload.path)
            .bind(payload.title)
            .bind(payload.content)
            .bind(payload.content_hash)
            .bind(payload.prev_version)
            .bind(payload.applied_version)
            .bind(env.ciphertext)
            .bind(env.nonce)
            .bind(env.key_epoch)
            .bind(env.aad_version)
            .bind(env.chunk_refs)
            .fetch_one(tx.as_mut())
            .await?;

        Self::advance_high_watermark_tx(tx, payload.user_id, op_seq).await?;

        let _ = sqlx::query(
            r#"
            INSERT INTO outbox (topic, key, payload)
            VALUES ($1, $2, $3)
            "#,
        )
        .bind("sync.document.changed")
        .bind(format!("{}:{}", payload.user_id, payload.path))
        .bind(serde_json::json!({
            "user_id": payload.user_id,
            "device_id": payload.device_uuid,
            "path": payload.path,
            "seq": op_seq,
            "action": payload.action.as_db_str(),
            "applied_version": payload.applied_version,
            "conflict_id": payload.conflict_id
        }))
        .execute(tx.as_mut())
        .await?;

        Self::notify_sync_event_tx(
            tx,
            payload.origin_instance_id,
            SyncHubEvent::Delta(SyncDeltaEvent {
                user_id: payload.user_id,
                device_id: payload.device_uuid,
                high_watermark_seq: op_seq,
                op_count: 1,
                conflict_id: Some(payload.conflict_id),
            }),
        )
        .await?;

        Ok(op_seq)
    }

    /// Locks the head a resolution is about to replace, and refuses if it is not
    /// the one the resolver saw: a document edited since would otherwise lose
    /// that edit without anybody having read it.
    ///
    /// The resolver saw `head_version` when it says so, and otherwise the
    /// version recorded with the conflict. A document without a head is at
    /// version 0, as it is for pushes.
    async fn lock_reviewed_head(
        tx: &mut Transaction<'_, Postgres>,
        ctx: &ResolveContext<'_>,
    ) -> AppResult<Option<HeadSnapshotRow>> {
        let head = sqlx::query_as::<_, HeadSnapshotRow>(
            r#"
            SELECT version, title
            FROM document_heads
            WHERE user_id = $1 AND path = $2
            FOR UPDATE
            "#,
        )
        .bind(ctx.user_id)
        .bind(&ctx.conflict.path)
        .fetch_optional(tx.as_mut())
        .await?;
        let current = head.as_ref().map_or(0, |head| head.version);
        let reviewed = ctx
            .head_version
            .or(ctx.conflict.server_version)
            .unwrap_or(0);
        if current != reviewed {
            return Err(AppError::Conflict(format!(
                "{} is now at version {current}, not {reviewed}; pull it and resolve again with head_version {current}",
                ctx.conflict.path
            )));
        }
        Ok(head)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        INSERT_RESOLVED_OP_SQL, LOCK_CONFLICT_FOR_RESOLVE_SQL, RESOLVE_CONFLICT_UPDATE_SQL,
    };

    #[test]
    fn resolve_conflict_sql_locks_and_enforces_pending_status() {
        let lock_upper = LOCK_CONFLICT_FOR_RESOLVE_SQL.to_ascii_uppercase();
        assert!(lock_upper.contains("FOR UPDATE"));
        assert!(lock_upper.contains("USER_ID = $1 AND ID = $2"));

        let update_upper = RESOLVE_CONFLICT_UPDATE_SQL.to_ascii_uppercase();
        assert!(
            update_upper.contains("AND STATUS = 'PENDING'"),
            "resolve_conflict must enforce pending status to prevent re-resolving"
        );
        assert!(
            update_upper.contains("CASE WHEN $3 IS NOT NULL THEN $7 ELSE CHUNK_REFS END"),
            "resolve_conflict must replace chunk_refs atomically when a merged envelope is supplied"
        );

        let op_upper = INSERT_RESOLVED_OP_SQL.to_ascii_uppercase();
        assert!(op_upper.contains("INSERT INTO DOCUMENT_OPS"));
        assert!(op_upper.contains("OP_ID"));
        assert!(op_upper.contains("APPLIED_VERSION"));
        assert!(op_upper.contains("RETURNING SEQ"));
    }
}
