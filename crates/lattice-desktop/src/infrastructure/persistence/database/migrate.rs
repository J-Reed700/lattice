//! Database migration utilities for upgrading existing databases
//!
//! This module provides a simple wrapper around sqlx's migration functionality.
//! Migrations are automatically discovered from the migrations/ directory.

use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::{Database, WriteTx};
use sha2::{Digest, Sha384};
use sqlx::migrate::Migrator;
use std::collections::HashMap;

fn embedded_migrator() -> Migrator {
    sqlx::migrate!("./migrations")
}

/// Latest embedded non-down migration version bundled into this binary.
pub fn latest_embedded_migration_version() -> Option<i64> {
    embedded_migrator()
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
        .map(|migration| migration.version)
        .max()
}

/// Run all pending migrations from the migrations/ directory
///
/// This function uses sqlx::migrate!() to automatically discover and run
/// migration files from the migrations/ directory at compile time. Stored
/// checksums that differ from the embedded ones only in line endings are
/// reconciled first. It is all one write unit: a start that fails changes nothing.
pub async fn run_migrations(db: &Database) -> Result<()> {
    tracing::info!("Starting database migrations...");

    let migrator = embedded_migrator();
    let mut tx = db.begin_write().await?;
    let reconciled = reconcile_line_endings(&mut tx, &migrator).await?;
    migrator
        .run_direct(None, &mut *tx, false)
        .await
        .map_err(|error| {
            let error_text = error.to_string();
            tracing::error!("Migration failed: {}", error_text);
            AppError::Database(format!("Migration failed: {}", error_text))
        })?;

    // Migrations may create or change indexes; let SQLite refresh only the
    // planner statistics that its bounded optimizer considers useful.
    sqlx::query("PRAGMA optimize").execute(&mut *tx).await?;
    tx.commit().await?;

    for version in reconciled {
        tracing::info!(
            version,
            "Migration checksum updated to this build's line endings"
        );
    }
    tracing::info!("All migrations completed successfully");
    Ok(())
}

/// Rewrites the stored checksum of an applied migration to the embedded one when it is the
/// checksum of the same SQL with the other line endings, and returns the versions it rewrote.
/// Any other difference is left for sqlx to refuse. Does nothing before `_sqlx_migrations`
/// exists.
pub(crate) async fn reconcile_line_endings(
    tx: &mut WriteTx,
    migrator: &Migrator,
) -> Result<Vec<i64>> {
    let has_table: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(&mut **tx)
    .await?;
    if has_table == 0 {
        return Ok(Vec::new());
    }

    let stored: HashMap<i64, Vec<u8>> =
        sqlx::query_as::<_, (i64, Vec<u8>)>("SELECT version, checksum FROM _sqlx_migrations")
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .collect();

    let mut reconciled = Vec::new();
    for migration in migrator
        .iter()
        .filter(|migration| !migration.migration_type.is_down_migration())
    {
        let Some(checksum) = stored.get(&migration.version) else {
            continue;
        };
        if checksum.as_slice() == &*migration.checksum
            || (!is_line_ending_variant(checksum, migration.sql.as_str())
                && !is_known_superseded_checksum(migration.version, checksum))
        {
            continue;
        }
        let updated = sqlx::query(
            "UPDATE _sqlx_migrations SET checksum = ?1 WHERE version = ?2 AND checksum = ?3",
        )
        .bind(&*migration.checksum)
        .bind(migration.version)
        .bind(checksum.as_slice())
        .execute(&mut **tx)
        .await?;
        if updated.rows_affected() == 1 {
            reconciled.push(migration.version);
        }
    }
    Ok(reconciled)
}

/// Whether `checksum` is the SHA-384 of `sql` with every line ending LF or with every one CRLF.
fn is_line_ending_variant(checksum: &[u8], sql: &str) -> bool {
    let lf = sql.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    [lf, crlf]
        .iter()
        .any(|variant| Sha384::digest(variant.as_bytes()).as_slice() == checksum)
}

/// Historical SHA-384 checksums of `20260921000000_established_fact_kind.sql`
/// (LF and CRLF) from builds released before the migration was fixed to
/// preserve `conversation_memory_evidence` across `DROP TABLE`.
///
/// Databases that already applied that migration in an earlier build must
/// continue opening cleanly without tripping sqlx's modified-migration guard,
/// while any unknown or tampered checksum is still strictly refused.
const ESTABLISHED_FACT_KIND_VERSION: i64 = 20260921000000;
const LEGACY_ESTABLISHED_FACT_KIND_LF_SHA384: [u8; 48] = [
    0x2b, 0x8f, 0xa3, 0xec, 0x9e, 0xac, 0x3b, 0xd9, 0x95, 0x68, 0x07, 0x1e, 0x6a, 0x9e, 0xf6, 0x45,
    0x6a, 0xd4, 0xde, 0x87, 0xe7, 0x81, 0xe9, 0x15, 0x11, 0x54, 0xd6, 0x69, 0x4d, 0xfb, 0xd7, 0xcd,
    0xa5, 0x74, 0x39, 0xce, 0xd3, 0x43, 0x0a, 0xbd, 0x04, 0x67, 0x34, 0xf7, 0xd5, 0x55, 0x4c, 0x97,
];
const LEGACY_ESTABLISHED_FACT_KIND_CRLF_SHA384: [u8; 48] = [
    0x84, 0x0b, 0x4a, 0x53, 0x88, 0x08, 0xd0, 0xdf, 0x1e, 0x7f, 0xc8, 0x68, 0x7c, 0xee, 0x5f, 0xea,
    0x1c, 0x6c, 0xfc, 0xb4, 0xa7, 0xce, 0x3f, 0x62, 0x72, 0xbb, 0xe9, 0x92, 0x75, 0x70, 0xd4, 0xd0,
    0xab, 0x2c, 0x91, 0x0d, 0x35, 0x43, 0x4b, 0xf2, 0x25, 0x87, 0x40, 0x25, 0x13, 0x81, 0x39, 0x04,
];

fn is_known_superseded_checksum(version: i64, checksum: &[u8]) -> bool {
    version == ESTABLISHED_FACT_KIND_VERSION
        && (checksum == LEGACY_ESTABLISHED_FACT_KIND_LF_SHA384.as_slice()
            || checksum == LEGACY_ESTABLISHED_FACT_KIND_CRLF_SHA384.as_slice())
}

#[cfg(test)]
mod tests;
