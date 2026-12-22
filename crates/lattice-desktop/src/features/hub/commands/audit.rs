//! Metadata-only Audit Log browsing, streamed JSONL export, document provenance
//! lookup, and staged-blob cleanup (`plugin:hub`).

use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubAuditEntryDto, HubAuditPageDto, HubAuditQueryDto, HubDocumentProvenanceDto,
    HubStagingStatusDto,
};
use crate::features::hub::repository::control_store::{
    self, AuditCursor, AuditQueryFilter, DEFAULT_AUDIT_PAGE_SIZE, MAX_AUDIT_PAGE_SIZE,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::AuditOutcomeClass;
use std::io::Write;
use std::path::Path;
use std::str::FromStr;

pub async fn hub_list_audit_entries_impl(
    db: &Database,
    query: Option<HubAuditQueryDto>,
) -> Result<HubAuditPageDto> {
    let q = query.unwrap_or_default();
    let outcome_class = match q.outcome_class.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            AuditOutcomeClass::from_str(raw).map_err(AppError::InvalidInput)?
        }
        _ => AuditOutcomeClass::All,
    };
    let cursor = match q.cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(AuditCursor::decode(raw).map_err(map_hub_err)?),
        None => None,
    };
    let page_size = q
        .page_size
        .unwrap_or(DEFAULT_AUDIT_PAGE_SIZE)
        .clamp(1, MAX_AUDIT_PAGE_SIZE);

    let page = control_store::list_audit_entries(
        db,
        &AuditQueryFilter {
            client_id: q.client_id,
            operation: q.operation,
            outcome_class,
            cursor,
            page_size,
        },
    )
    .await
    .map_err(map_hub_err)?;

    Ok(HubAuditPageDto {
        entries: page
            .entries
            .into_iter()
            .map(|e| HubAuditEntryDto {
                id: e.id,
                at: e.at,
                client_id: e.client_id,
                client_name: e.client_name,
                operation: e.operation,
                outcome: e.outcome,
                result_count: e.result_count,
                latency_ms: e.latency_ms,
            })
            .collect(),
        next_cursor: page.next_cursor,
    })
}

/// Streams matching audit entries in bounded batches (`MAX_AUDIT_PAGE_SIZE`)
/// directly to a JSONL file without buffering the entire audit table in RAM.
pub async fn hub_export_audit_jsonl_impl(
    db: &Database,
    query: Option<HubAuditQueryDto>,
    output_path: String,
) -> Result<u64> {
    let trimmed = output_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Export path is required".into()));
    }
    let path = Path::new(trimmed);
    let q = query.unwrap_or_default();
    let outcome_class = match q.outcome_class.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            AuditOutcomeClass::from_str(raw).map_err(AppError::InvalidInput)?
        }
        _ => AuditOutcomeClass::All,
    };

    let file = std::fs::File::create(path).map_err(|e| {
        AppError::InternalError(format!("Failed to create audit export file {trimmed}: {e}"))
    })?;
    let mut writer = std::io::BufWriter::new(file);
    let mut cursor: Option<AuditCursor> = None;
    let mut exported: u64 = 0;

    loop {
        let page = control_store::list_audit_entries(
            db,
            &AuditQueryFilter {
                client_id: q.client_id.clone(),
                operation: q.operation.clone(),
                outcome_class,
                cursor: cursor.clone(),
                page_size: MAX_AUDIT_PAGE_SIZE,
            },
        )
        .await
        .map_err(map_hub_err)?;

        for entry in page.entries {
            let dto = HubAuditEntryDto {
                id: entry.id,
                at: entry.at,
                client_id: entry.client_id,
                client_name: entry.client_name,
                operation: entry.operation,
                outcome: entry.outcome,
                result_count: entry.result_count,
                latency_ms: entry.latency_ms,
            };
            serde_json::to_writer(&mut writer, &dto).map_err(|e| {
                AppError::InternalError(format!("Failed to serialize audit entry: {e}"))
            })?;
            writer.write_all(b"\n").map_err(|e| {
                AppError::InternalError(format!("Failed to write audit newline: {e}"))
            })?;
            exported = exported.saturating_add(1);
        }

        match page.next_cursor {
            Some(next) => {
                cursor = Some(AuditCursor::decode(&next).map_err(map_hub_err)?);
                tokio::task::yield_now().await;
            }
            None => break,
        }
    }

    writer.flush().map_err(|e| {
        AppError::InternalError(format!("Failed to flush audit export file {trimmed}: {e}"))
    })?;
    Ok(exported)
}

pub async fn hub_get_document_provenance_impl(
    db: &Database,
    document_id: String,
) -> Result<Option<HubDocumentProvenanceDto>> {
    let trimmed = document_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Document ID is required".into()));
    }
    let row = control_store::get_document_provenance(db, trimmed)
        .await
        .map_err(map_hub_err)?;
    Ok(row.map(|r| HubDocumentProvenanceDto {
        document_id: r.document_id,
        instance_id: r.instance_id,
        client_id: r.client_id,
        client_name: r.client_name,
        trust: r.trust,
        observed_at: r.observed_at,
    }))
}

pub async fn hub_get_staging_status_impl(db: &Database) -> Result<HubStagingStatusDto> {
    let row = control_store::get_staging_status(db)
        .await
        .map_err(map_hub_err)?;
    Ok(HubStagingStatusDto {
        blob_count: row.blob_count,
        total_bytes: row.total_bytes,
        oldest_uploaded_at: row.oldest_uploaded_at,
    })
}

pub async fn hub_sweep_staged_blobs_impl(db: &Database, data_dir: &Path) -> Result<u32> {
    let staging = FsBlobStaging::new(db.clone(), BlobStagingConfig::for_data_dir(data_dir));
    let report = staging.sweep_expired().await.map_err(map_hub_err)?;
    let total = report.removed_blobs.saturating_add(report.removed_parts);
    Ok(u32::try_from(total).unwrap_or(u32::MAX))
}
