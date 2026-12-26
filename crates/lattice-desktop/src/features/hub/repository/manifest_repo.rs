//! Scoped SQLite queries backing `DocumentManifest` and `BlobReader`.
//!
//! Enforces every mandatory scope invariant via `push_document_scope`:
//! - Private chat attachments (`owner_conversation_id IS NOT NULL`) excluded.
//! - Multi-space max-sensitivity dominance (any `restricted` or above-ceiling
//!   space excludes the entire document).
//! - Unfiled documents respect `default_sensitivity`.
//! - Manifest entries expose ONLY granted `VaultSummary` values, with
//!   `GrantableSensitivity` making `restricted` unrepresentable.

use super::scope_sql::{load_document_provenance_on, push_document_scope, PageProvenance};
use crate::features::hub::scope::{
    decode_sync_seq_cursor, encode_sync_seq_cursor, parse_sensitivity, required_timestamp,
    sound_row,
};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ContentDigest, GrantableSensitivity, HubError, HubResult, ImportFilename, InstanceId, ListPage,
    ManifestEntry, ManifestQuery, Sensitivity, VaultId, VaultSelector, VaultSummary,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashMap;
use std::str::FromStr;

/// Records the hub's active `default_vault_sensitivity` in `hub_scope_state`
/// and bumps `documents.sync_seq` on all unfiled library documents whenever it
/// changes so incremental spokes immediately pick up newly visible unfiled docs.
pub async fn sync_default_vault_sensitivity(
    db: &Database,
    sensitivity: Sensitivity,
) -> HubResult<()> {
    let label = sensitivity.as_str();
    let mut tx = db
        .begin_write()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin write tx: {err}")))?;
    let existing: Option<String> =
        sqlx::query_scalar("SELECT default_sensitivity FROM hub_scope_state WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to read default_sensitivity state: {err}"))
            })?
            .flatten();
    if existing.as_deref() != Some(label) {
        sqlx::query(
            "UPDATE hub_scope_state \
             SET sync_seq = sync_seq + 1, default_sensitivity = ? \
             WHERE id = 1",
        )
        .bind(label)
        .execute(&mut *tx)
        .await
        .map_err(|err| {
            HubError::Internal(format!("failed to update default_sensitivity state: {err}"))
        })?;
        // Only bump unfiled docs when changing from an existing recorded value
        // (initial NULL -> default already has backfilled `sync_seq`).
        if existing.is_some() {
            sqlx::query(
                "UPDATE documents \
                 SET sync_seq = (SELECT sync_seq FROM hub_scope_state WHERE id = 1) \
                 WHERE owner_conversation_id IS NULL \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM document_space_memberships m \
                       WHERE m.document_id = documents.id \
                   )",
            )
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                HubError::Internal(format!(
                    "failed to bump unfiled documents sync_seq on sensitivity change: {err}"
                ))
            })?;
        }
    }
    tx.commit().await.map_err(|err| {
        HubError::Internal(format!("failed to commit default_sensitivity state: {err}"))
    })?;
    Ok(())
}

/// Lists a deterministic `(sync_seq, id)` keyset page of readable documents
/// strictly inside `scope`, inside **one** SQLite read transaction.
///
/// Ordering by the trigger-maintained integer `sync_seq` (instead of text
/// timestamps) avoids mixed timestamp format bugs, commit-order lock races,
/// and missed visibility transitions (membership add/remove/update, space
/// sensitivity changes, and default sensitivity changes).
pub async fn list_manifest_page(
    db: &Database,
    query: &ManifestQuery,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
    instance_id: &InstanceId,
) -> HubResult<ListPage<ManifestEntry>> {
    query
        .validate()
        .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
    if scope.read_ceiling().is_none() {
        return Ok(ListPage::new(Vec::new(), None));
    }

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.id, d.checksum, d.file_name, d.mime_type, d.canonical_url, \
                d.size_bytes, d.created_at, d.updated_at, d.sync_seq \
         FROM documents d \
         WHERE length(d.checksum) = 64",
    );
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    if let Some(ref cursor) = query.cursor {
        let (after_sync_seq, after_id) = decode_sync_seq_cursor(cursor)?;
        qb.push(" AND (d.sync_seq > ");
        qb.push_bind(after_sync_seq);
        qb.push(" OR (d.sync_seq = ");
        qb.push_bind(after_sync_seq);
        qb.push(" AND d.id > ");
        qb.push_bind(after_id);
        qb.push("))");
    }

    let fetch = query.limit.saturating_add(1) as i64;
    qb.push(" ORDER BY d.sync_seq ASC, d.id ASC LIMIT ");
    qb.push_bind(fetch);

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let mut rows =
        qb.build().fetch_all(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to query document manifest: {err}"))
        })?;

    let has_more = rows.len() > query.limit;
    if has_more {
        rows.truncate(query.limit);
    }

    let doc_ids: Vec<String> = rows.iter().map(|r| r.get::<String, _>("id")).collect();
    let provenance = load_document_provenance_on(&mut read, &doc_ids).await?;
    let vaults_map = load_vault_summaries_on(&mut read, &doc_ids, scope.vaults()).await?;

    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let mut last_key: Option<(i64, String)> = None;
    let mut items = Vec::with_capacity(rows.len());
    let mut omitted = 0;
    for row in rows {
        let doc_id: String = row.get("id");
        let checksum_raw: String = row.get("checksum");
        last_key = Some((row.get("sync_seq"), doc_id.clone()));

        let Ok(sha256) = ContentDigest::from_str(&checksum_raw) else {
            // Skip rows with non-hex legacy checksums without aborting the page.
            continue;
        };
        let vaults = vaults_map.get(&doc_id).cloned().unwrap_or_default();
        let entry = row_to_manifest_entry(&row, sha256, vaults, &provenance, instance_id);
        match sound_row("document", &doc_id, entry) {
            Some(entry) => items.push(entry),
            None => omitted += 1,
        }
    }

    let watermark = last_key
        .as_ref()
        .map(|(sync_seq, id)| encode_sync_seq_cursor(*sync_seq, id))
        .transpose()?;
    let next = if has_more { watermark.clone() } else { None };
    Ok(ListPage::new(items, next)
        .with_watermark(watermark)
        .with_omitted(omitted))
}

fn row_to_manifest_entry(
    row: &SqliteRow,
    sha256: ContentDigest,
    vaults: Vec<VaultSummary>,
    provenance: &PageProvenance,
    instance_id: &InstanceId,
) -> HubResult<ManifestEntry> {
    let document_id: String = row.get("id");
    let file_name: String = row.get("file_name");
    let created_raw: String = row.get("created_at");
    let updated_raw: String = row.get("updated_at");
    Ok(ManifestEntry {
        filename: sanitize_import_filename(&file_name, &sha256)?,
        sha256,
        title: file_name,
        mime_type: row.get("mime_type"),
        source_url: row.get("canonical_url"),
        size_bytes: u64::try_from(row.get::<i64, _>("size_bytes")).unwrap_or(0),
        vaults,
        provenance: provenance.of(&document_id, instance_id, &created_raw)?,
        created_at: required_timestamp("created_at", &created_raw)?,
        updated_at: required_timestamp("updated_at", &updated_raw)?,
        document_id,
    })
}

/// Resolves `(file_path, mime_type)` for a readable non-chat document matching
/// `sha256` strictly inside `scope` (returns `Ok(None)` if absent or forbidden).
pub async fn resolve_readable_blob_path(
    db: &Database,
    sha256: &ContentDigest,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<Option<(String, Option<String>)>> {
    if scope.read_ceiling().is_none() {
        return Ok(None);
    }

    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.file_path, d.mime_type FROM documents d WHERE d.checksum = ",
    );
    qb.push_bind(sha256.to_hex());
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;
    qb.push(" ORDER BY d.created_at ASC, d.id ASC LIMIT 1");

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let row = qb
        .build()
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to resolve readable blob: {err}")))?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(row.map(|row| (row.get("file_path"), row.get("mime_type"))))
}

async fn load_vault_summaries_on(
    conn: &mut SqliteConnection,
    document_ids: &[String],
    granted_vaults: &VaultSelector,
) -> HubResult<HashMap<String, Vec<VaultSummary>>> {
    if document_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids_json = serde_json::to_string(document_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize document ids: {err}")))?;

    let rows = sqlx::query(
        "SELECT m.document_id, s.id, s.name, s.sensitivity \
         FROM document_space_memberships m \
         JOIN conversation_spaces s ON s.id = m.space_id \
         WHERE m.document_id IN (SELECT value FROM json_each(?)) \
         ORDER BY m.document_id, s.id",
    )
    .bind(ids_json)
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load vault summaries: {err}")))?;

    let mut map: HashMap<String, Vec<VaultSummary>> = HashMap::new();
    for row in rows {
        let doc_id: String = row.get("document_id");
        let space_id_raw: String = row.get("id");
        let name: String = row.get("name");
        let sensitivity_raw: String = row.get("sensitivity");

        let vault_id = VaultId::new(space_id_raw)
            .map_err(|err| HubError::Internal(format!("invalid space_id in database: {err}")))?;
        if !granted_vaults.contains(&vault_id) {
            continue;
        }
        let sensitivity = parse_sensitivity(&sensitivity_raw)?;
        let grantable = match sensitivity {
            Sensitivity::Public => GrantableSensitivity::PUBLIC,
            Sensitivity::Personal => GrantableSensitivity::PERSONAL,
            Sensitivity::Sensitive => GrantableSensitivity::SENSITIVE,
            // `Restricted` spaces can never appear in a manifest summary.
            Sensitivity::Restricted => continue,
        };
        map.entry(doc_id).or_default().push(VaultSummary {
            id: vault_id,
            name,
            sensitivity: grantable,
        });
    }
    Ok(map)
}

fn sanitize_import_filename(raw: &str, sha256: &ContentDigest) -> HubResult<ImportFilename> {
    let trimmed = raw.trim();
    if let Ok(valid) = ImportFilename::new(trimmed.to_owned()) {
        return Ok(valid);
    }
    let cleaned: String = trimmed
        .chars()
        .map(|ch| {
            if matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || ch.is_control()
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let cleaned = cleaned
        .trim_end_matches(|ch: char| ch == '.' || ch.is_whitespace())
        .trim_start();
    if let Ok(valid) = ImportFilename::new(cleaned.to_owned()) {
        return Ok(valid);
    }
    ImportFilename::new(format!("{}.bin", sha256.to_hex()))
        .map_err(|err| HubError::Internal(format!("failed to build fallback filename: {err}")))
}

#[cfg(test)]
mod tests {
    use super::sanitize_import_filename;
    use lattice_hub::domain::ContentDigest;

    #[test]
    fn sanitize_import_filename_neutralizes_windows_prefixes_ads_and_reserved_names() {
        let Ok(digest) = ContentDigest::from_hex(&"a".repeat(64)) else {
            return;
        };
        let fallback = format!("{}.bin", digest.to_hex());

        assert_eq!(
            sanitize_import_filename("C:evil.dll", &digest)
                .map(|f| f.into_inner())
                .ok()
                .as_deref(),
            Some("C_evil.dll")
        );
        assert_eq!(
            sanitize_import_filename("file:ads", &digest)
                .map(|f| f.into_inner())
                .ok()
                .as_deref(),
            Some("file_ads")
        );
        assert_eq!(
            sanitize_import_filename("CON.txt", &digest)
                .map(|f| f.into_inner())
                .ok()
                .as_deref(),
            Some(fallback.as_str())
        );
        assert_eq!(
            sanitize_import_filename("notes.", &digest)
                .map(|f| f.into_inner())
                .ok()
                .as_deref(),
            Some("notes")
        );
        assert_eq!(
            sanitize_import_filename("...", &digest)
                .map(|f| f.into_inner())
                .ok()
                .as_deref(),
            Some(fallback.as_str())
        );
    }
}
