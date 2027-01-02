//! Per-device credential persistence (`sync_devices`) and instant revocation.

use chrono::{DateTime, Utc};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::PgSyncRepository;
use crate::error::{AppError, AppResult};
use crate::sync::events::SyncHubEvent;
use crate::sync::repository::{DeviceCredentialRegistration, DeviceRecord, SyncDeviceAuthRecord};

#[derive(sqlx::FromRow)]
struct SyncDeviceRow {
    device_id: Uuid,
    user_id: i64,
    token_hash: String,
    public_key: Option<String>,
    revoked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ExistingSyncDeviceRow {
    user_id: i64,
    revoked_at: Option<DateTime<Utc>>,
}

impl PgSyncRepository {
    pub(super) async fn upsert_device_record(
        &self,
        user_id: i64,
        device_id: Uuid,
        device_name: String,
        auth: Option<DeviceCredentialRegistration>,
    ) -> AppResult<DeviceRecord> {
        let mut tx = self.pool.begin().await?;

        let record = sqlx::query_as::<_, DeviceRecord>(
            r#"
            INSERT INTO devices (user_id, device_uuid, device_name, last_seen_at)
            VALUES ($1, $2, $3, now())
            ON CONFLICT (user_id, device_uuid)
            DO UPDATE SET
              device_name = EXCLUDED.device_name,
              last_seen_at = now()
            RETURNING
              id,
              user_id,
              device_uuid,
              device_name,
              last_seen_at,
              created_at
            "#,
        )
        .bind(user_id)
        .bind(device_id)
        .bind(device_name)
        .fetch_one(tx.as_mut())
        .await?;

        if let Some(credential) = auth {
            Self::upsert_sync_device_credential_tx(&mut tx, user_id, device_id, &credential)
                .await?;
        }

        tx.commit().await?;
        Ok(record)
    }

    async fn upsert_sync_device_credential_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: i64,
        device_id: Uuid,
        credential: &DeviceCredentialRegistration,
    ) -> AppResult<()> {
        if let Some(existing) = sqlx::query_as::<_, ExistingSyncDeviceRow>(
            r#"
            SELECT user_id, revoked_at
            FROM sync_devices
            WHERE device_id = $1
            FOR UPDATE
            "#,
        )
        .bind(device_id)
        .fetch_optional(tx.as_mut())
        .await?
        {
            if existing.user_id != user_id {
                return Err(AppError::Conflict(format!(
                    "device {device_id} is registered to another tenant",
                )));
            }
            if existing.revoked_at.is_some() {
                return Err(AppError::Conflict(format!(
                    "device {device_id} has been revoked",
                )));
            }
        }

        let result = sqlx::query(
            r#"
            INSERT INTO sync_devices (device_id, user_id, token_hash, public_key, last_seen_at)
            VALUES ($1, $2, $3, $4, now())
            ON CONFLICT (device_id)
            DO UPDATE SET
              token_hash = EXCLUDED.token_hash,
              public_key = COALESCE(EXCLUDED.public_key, sync_devices.public_key),
              last_seen_at = now()
            WHERE sync_devices.user_id = EXCLUDED.user_id
              AND sync_devices.revoked_at IS NULL
            "#,
        )
        .bind(device_id)
        .bind(user_id)
        .bind(&credential.token_hash)
        .bind(&credential.public_key)
        .execute(tx.as_mut())
        .await;

        match result {
            Ok(done) if done.rows_affected() == 0 => Err(AppError::Conflict(format!(
                "device {device_id} is revoked or belongs to another tenant",
            ))),
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23505") => Err(
                AppError::Conflict("device token hash is already registered".to_string()),
            ),
            Err(error) => Err(error.into()),
        }
    }

    /// Lock-free active credential lookup used by auth middleware so concurrent
    /// requests from the same device never serialize behind a row lock or write
    /// WAL on every read.
    pub(super) async fn find_active_device_token(
        &self,
        token_hash: &str,
    ) -> AppResult<Option<SyncDeviceAuthRecord>> {
        let row = sqlx::query_as::<_, SyncDeviceRow>(
            r#"
            SELECT
              device_id,
              user_id,
              token_hash,
              public_key,
              revoked_at,
              created_at,
              last_seen_at
            FROM sync_devices
            WHERE token_hash = $1
              AND revoked_at IS NULL
            "#,
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|item| SyncDeviceAuthRecord {
            device_id: item.device_id,
            user_id: item.user_id,
            token_hash: item.token_hash,
            public_key: item.public_key,
            revoked_at: item.revoked_at,
            created_at: item.created_at,
            last_seen_at: item.last_seen_at,
        }))
    }

    /// Throttled `last_seen_at` update guarded by a 60-second staleness window
    /// in SQL so concurrent requests never contend on the same device row.
    pub(super) async fn touch_device_last_seen(&self, device_id: Uuid) -> AppResult<()> {
        let _ = sqlx::query(
            r#"
            UPDATE sync_devices
            SET last_seen_at = now()
            WHERE device_id = $1
              AND revoked_at IS NULL
              AND last_seen_at < now() - interval '60 seconds'
            "#,
        )
        .bind(device_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub(super) async fn revoke_sync_device(
        &self,
        user_id: i64,
        device_id: Uuid,
    ) -> AppResult<DateTime<Utc>> {
        let mut tx = self.pool.begin().await?;
        let revoked_at = sqlx::query_scalar::<_, DateTime<Utc>>(
            r#"
            UPDATE sync_devices
            SET revoked_at = COALESCE(revoked_at, now())
            WHERE user_id = $1 AND device_id = $2
            RETURNING revoked_at
            "#,
        )
        .bind(user_id)
        .bind(device_id)
        .fetch_optional(tx.as_mut())
        .await?
        .ok_or_else(|| AppError::NotFound(format!("sync device not found: {device_id}")))?;

        Self::notify_sync_event_tx(
            &mut tx,
            self.instance_id,
            SyncHubEvent::DeviceRevoked { user_id, device_id },
        )
        .await?;

        tx.commit().await?;
        Ok(revoked_at)
    }
}
