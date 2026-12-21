//! Scoped SQLite queries backing `DocumentManifest` and `BlobReader`.
//!
//! Enforces every mandatory scope invariant via `push_document_scope`:
//! - Private chat attachments (`owner_conversation_id IS NOT NULL`) excluded.
//! - Multi-space max-sensitivity dominance (any `restricted` or above-ceiling
//!   space excludes the entire document).
//! - Unfiled documents respect `default_sensitivity`.
//! - Manifest entries expose ONLY granted `VaultSummary` values, with
//!   `GrantableSensitivity` making `restricted` unrepresentable.

use super::scope_sql::{
    default_owner_provenance, load_document_provenance_on, push_document_scope,
};
use crate::features::hub::scope::{
    decode_manifest_cursor, encode_manifest_cursor, parse_sensitivity, parse_timestamp,
};
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ContentDigest, GrantableSensitivity, HubError, HubResult, ImportFilename, InstanceId, ListPage,
    ManifestEntry, ManifestQuery, Sensitivity, VaultId, VaultSelector, VaultSummary,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection};
use std::collections::HashMap;
use std::str::FromStr;

/// Lists a deterministic `(updated_at, id)` keyset page of readable documents
/// strictly inside `scope`, inside **one** SQLite read transaction.
///
/// Ordering by `updated_at` (which advances when an older document is added to
/// a granted vault via `trg_hub_doc_space_touch_updated_at`) ensures incremental
/// spoke sync picks up newly linked documents without missing older rows.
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
                d.size_bytes, d.created_at, d.updated_at \
         FROM documents d \
         WHERE length(d.checksum) = 64",
    );
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    if let Some(ref cursor) = query.cursor {
        let (after_updated_at, after_id) = decode_manifest_cursor(cursor)?;
        qb.push(" AND (d.updated_at > ");
        qb.push_bind(after_updated_at.clone());
        qb.push(" OR (d.updated_at = ");
        qb.push_bind(after_updated_at);
        qb.push(" AND d.id > ");
        qb.push_bind(after_id);
        qb.push("))");
    }

    let fetch = query.limit.saturating_add(1) as i64;
    qb.push(" ORDER BY d.updated_at ASC, d.id ASC LIMIT ");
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
    let provenance_map = load_document_provenance_on(&mut read, &doc_ids).await?;
    let vaults_map = load_vault_summaries_on(&mut read, &doc_ids, scope.vaults()).await?;

    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    let mut last_key: Option<(String, String)> = None;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let doc_id: String = row.get("id");
        let checksum_raw: String = row.get("checksum");
        let created_raw: String = row.get("created_at");
        let updated_raw: String = row.get("updated_at");
        last_key = Some((updated_raw.clone(), doc_id.clone()));

        let Ok(sha256) = ContentDigest::from_str(&checksum_raw) else {
            // Skip rows with non-hex legacy checksums without aborting the page.
            continue;
        };
        let file_name_raw: String = row.get("file_name");
        let filename = sanitize_import_filename(&file_name_raw, &sha256)?;
        let size_bytes = u64::try_from(row.get::<i64, _>("size_bytes")).unwrap_or(0);
        let mime_type: Option<String> = row.get("mime_type");
        let source_url: Option<String> = row.get("canonical_url");
        let created_at = parse_timestamp(&created_raw).unwrap_or_else(Utc::now);
        let updated_at = parse_timestamp(&updated_raw).unwrap_or(created_at);
        let provenance = provenance_map
            .get(&doc_id)
            .cloned()
            .unwrap_or_else(|| default_owner_provenance(instance_id, &created_raw));
        let vaults = vaults_map.get(&doc_id).cloned().unwrap_or_default();

        items.push(ManifestEntry {
            document_id: doc_id,
            sha256,
            filename,
            title: file_name_raw,
            mime_type,
            source_url,
            size_bytes,
            vaults,
            provenance,
            created_at,
            updated_at,
        });
    }

    let watermark = last_key
        .as_ref()
        .map(|(created_at, id)| encode_manifest_cursor(created_at, id))
        .transpose()?;
    let next = if has_more { watermark.clone() } else { None };
    Ok(ListPage::new(items, next).with_watermark(watermark))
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
            if matches!(ch, '/' | '\\') || ch.is_control() {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let cleaned = cleaned.trim();
    if let Ok(valid) = ImportFilename::new(cleaned.to_owned()) {
        return Ok(valid);
    }
    ImportFilename::new(format!("{}.bin", sha256.to_hex()))
        .map_err(|err| HubError::Internal(format!("failed to build fallback filename: {err}")))
}
