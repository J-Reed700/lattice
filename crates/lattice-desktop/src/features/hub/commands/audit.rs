//! Metadata-only Audit Log browsing, streamed JSONL export, document provenance
//! lookup, and staged-blob cleanup (`plugin:hub`).

use crate::features::hub::blob_staging::{BlobStagingConfig, FsBlobStaging};
use crate::features::hub::commands::map_hub_err;
use crate::features::hub::dto::{
    HubAuditEntryDto, HubAuditPageDto, HubAuditQueryDto, HubDocumentProvenanceDto,
    HubStagingStatusDto,
};
use crate::features::hub::repository::control_store::{
    self, AuditCursor, AuditQueryFilter, HubAuditEntryRow, DEFAULT_AUDIT_PAGE_SIZE,
    MAX_AUDIT_PAGE_SIZE,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::AuditOutcomeClass;
use std::path::Path;
use std::str::FromStr;
use tokio::io::AsyncWriteExt;

fn audit_filter(
    query: HubAuditQueryDto,
    cursor: Option<AuditCursor>,
    page_size: u32,
) -> Result<AuditQueryFilter> {
    let outcome_class = match query.outcome_class.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            AuditOutcomeClass::from_str(raw).map_err(AppError::InvalidInput)?
        }
        _ => AuditOutcomeClass::All,
    };
    Ok(AuditQueryFilter {
        client_id: query.client_id,
        operation: query.operation,
        outcome_class,
        cursor,
        page_size,
    })
}

fn audit_entry_dto(entry: HubAuditEntryRow) -> HubAuditEntryDto {
    HubAuditEntryDto {
        id: entry.id,
        at: entry.at,
        client_id: entry.client_id,
        client_name: entry.client_name,
        operation: entry.operation,
        outcome: entry.outcome,
        result_count: entry.result_count,
        latency_ms: entry.latency_ms,
    }
}

pub async fn hub_list_audit_entries_impl(
    db: &Database,
    query: Option<HubAuditQueryDto>,
) -> Result<HubAuditPageDto> {
    let query = query.unwrap_or_default();
    let cursor = match query
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(AuditCursor::decode(raw).map_err(map_hub_err)?),
        None => None,
    };
    let page_size = query
        .page_size
        .unwrap_or(DEFAULT_AUDIT_PAGE_SIZE)
        .clamp(1, MAX_AUDIT_PAGE_SIZE);
    let page = control_store::list_audit_entries(db, &audit_filter(query, cursor, page_size)?)
        .await
        .map_err(map_hub_err)?;

    Ok(HubAuditPageDto {
        entries: page.entries.into_iter().map(audit_entry_dto).collect(),
        next_cursor: page.next_cursor,
    })
}

/// Writes every audit entry that matches `query` to `target` as JSON Lines, one
/// page (`MAX_AUDIT_PAGE_SIZE`) in memory at a time, and returns how many.
///
/// The entries are gathered in a temporary file first, so an export that fails
/// while reading leaves the file the user chose to replace as it was.
pub async fn hub_export_audit_jsonl_impl(
    db: &Database,
    query: Option<HubAuditQueryDto>,
    target: &Path,
) -> Result<u64> {
    let failed = |error: std::io::Error| {
        AppError::InternalError(format!("Couldn't export the audit log: {error}"))
    };
    let mut filter = audit_filter(query.unwrap_or_default(), None, MAX_AUDIT_PAGE_SIZE)?;
    let gathered = tempfile::NamedTempFile::new().map_err(failed)?;
    let mut file = tokio::fs::File::from_std(gathered.reopen().map_err(failed)?);
    let mut exported: u64 = 0;

    loop {
        let page = control_store::list_audit_entries(db, &filter)
            .await
            .map_err(map_hub_err)?;
        let mut lines = Vec::new();
        for entry in page.entries {
            serde_json::to_writer(&mut lines, &audit_entry_dto(entry)).map_err(|error| {
                AppError::InternalError(format!("Couldn't export an audit entry: {error}"))
            })?;
            lines.push(b'\n');
            exported = exported.saturating_add(1);
        }
        file.write_all(&lines).await.map_err(failed)?;
        match page.next_cursor {
            Some(next) => filter.cursor = Some(AuditCursor::decode(&next).map_err(map_hub_err)?),
            None => break,
        }
    }

    file.flush().await.map_err(failed)?;
    tokio::fs::copy(gathered.path(), target)
        .await
        .map_err(failed)?;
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
