//! Batched SQLite writer for metadata-only `hub_audit` records.

use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{AuditEntry, AuditOutcome, DeniedReason};

/// Persists a batch of audit entries inside one SQLite write transaction.
///
/// Only operation names, outcomes, IDs, timestamps, and latencies are stored —
/// never query strings, tokens, or passage/memory content.
pub async fn insert_audit_batch(
    db: &Database,
    entries: &[AuditEntry],
) -> std::result::Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| format!("failed to begin audit write tx: {err}"))?;

    for entry in entries {
        let outcome = format_outcome(&entry.outcome);
        let result_ids_json = serde_json::to_string(&entry.result_ids)
            .map_err(|err| format!("failed to serialize audit result ids: {err}"))?;
        let at = entry.at.to_rfc3339();
        let latency_ms = i64::try_from(entry.latency_ms).unwrap_or(i64::MAX);

        sqlx::query(
            "INSERT INTO hub_audit (at, client_id, operation, outcome, result_ids_json, latency_ms) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&at)
        .bind(entry.client_id.as_str())
        .bind(&entry.operation)
        .bind(outcome)
        .bind(&result_ids_json)
        .bind(latency_ms)
        .execute(&mut *tx)
        .await
        .map_err(|err| format!("failed to insert audit row: {err}"))?;
    }

    tx.commit()
        .await
        .map_err(|err| format!("failed to commit audit write tx: {err}"))?;
    Ok(())
}

/// Retention sweep deleting `hub_audit` rows strictly older than
/// `older_than_rfc3339` (uses `idx_hub_audit_at`) so the audit log cannot grow
/// without bound.
pub async fn prune_audit_before(
    db: &Database,
    older_than_rfc3339: &str,
) -> std::result::Result<u64, String> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| format!("failed to begin audit prune tx: {err}"))?;
    let deleted = sqlx::query("DELETE FROM hub_audit WHERE at < ?")
        .bind(older_than_rfc3339)
        .execute(&mut *tx)
        .await
        .map_err(|err| format!("failed to prune hub_audit rows: {err}"))?
        .rows_affected();
    tx.commit()
        .await
        .map_err(|err| format!("failed to commit audit prune tx: {err}"))?;
    Ok(deleted)
}

fn format_outcome(outcome: &AuditOutcome) -> String {
    match outcome {
        AuditOutcome::Ok => "ok".to_owned(),
        AuditOutcome::NotFound => "not_found".to_owned(),
        AuditOutcome::BlobNotFound => "blob_not_found".to_owned(),
        AuditOutcome::DigestMismatch => "digest_mismatch".to_owned(),
        AuditOutcome::PayloadTooLarge => "payload_too_large".to_owned(),
        AuditOutcome::QuotaExceeded => "quota_exceeded".to_owned(),
        AuditOutcome::FeatureDisabled => "feature_disabled".to_owned(),
        AuditOutcome::InvalidCursor => "invalid_cursor".to_owned(),
        AuditOutcome::InvalidQuery => "invalid_query".to_owned(),
        AuditOutcome::TimedOut => "timed_out".to_owned(),
        AuditOutcome::Cancelled => "cancelled".to_owned(),
        AuditOutcome::InternalError => "internal_error".to_owned(),
        AuditOutcome::Denied(reason) => match reason {
            DeniedReason::MissingCapability { capability } => {
                format!("denied:missing_capability:{capability}")
            }
            DeniedReason::NoReadAccess => "denied:no_read_access".to_owned(),
            DeniedReason::NoWriteAccess => "denied:no_write_access".to_owned(),
            DeniedReason::ForbiddenVault { vault } => {
                format!("denied:forbidden_vault:{vault}")
            }
        },
    }
}
