//! Shared SQL scope predicates and document-set loaders for Memory Hub.
//!
//! Enforces every mandatory scope invariant in one place:
//! 1. Private chat attachments (`documents.owner_conversation_id IS NOT NULL`)
//!    are unconditionally excluded.
//! 2. Multi-space documents obey **max-sensitivity dominance**: if *any* space
//!    a document belongs to is `restricted` or exceeds `read_ceiling`, the
//!    document is excluded even when it also sits in a granted space.
//! 3. Unfiled documents (zero space memberships) inherit `default_sensitivity`
//!    and are never returned when `vaults` is `VaultSelector::Only(...)`.
//! 4. FTS filtering binds only vault IDs (never a 50k-ID document JSON list).

use crate::features::hub::scope::{
    parse_sensitivity, parse_trust, required_timestamp, sensitivity_rank, vault_ids_json,
};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    ClientId, GrantableSensitivity, HubError, HubResult, InstanceId, Provenance, Sensitivity,
    Trust, VaultId, VaultSelector,
};
use lattice_hub::policy::EffectiveScope;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};
use std::collections::{HashMap, HashSet};

/// Known SQL aliases for `conversation_spaces.sensitivity`.
///
/// Using a closed enum prevents unknown alias strings from silently emitting
/// an unqualified column reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitivityAlias {
    Deny,
    Space,
    ScopedSpace,
    TombstoneSpace,
    TombstoneSourceSpace,
}

/// SQL expression mapping a sensitivity column to an ordinal rank, failing
/// closed to `3` (`restricted`) on any unrecognized value.
pub const fn sensitivity_rank_sql(alias: SensitivityAlias) -> &'static str {
    match alias {
        SensitivityAlias::Deny => {
            "CASE s_deny.sensitivity \
             WHEN 'public' THEN 0 \
             WHEN 'personal' THEN 1 \
             WHEN 'sensitive' THEN 2 \
             WHEN 'restricted' THEN 3 \
             ELSE 3 END"
        }
        SensitivityAlias::Space => {
            "CASE cs.sensitivity \
             WHEN 'public' THEN 0 \
             WHEN 'personal' THEN 1 \
             WHEN 'sensitive' THEN 2 \
             WHEN 'restricted' THEN 3 \
             ELSE 3 END"
        }
        SensitivityAlias::ScopedSpace => {
            "CASE cs_scope.sensitivity \
             WHEN 'public' THEN 0 \
             WHEN 'personal' THEN 1 \
             WHEN 'sensitive' THEN 2 \
             WHEN 'restricted' THEN 3 \
             ELSE 3 END"
        }
        SensitivityAlias::TombstoneSpace => {
            "CASE cs_ht.sensitivity \
             WHEN 'public' THEN 0 \
             WHEN 'personal' THEN 1 \
             WHEN 'sensitive' THEN 2 \
             WHEN 'restricted' THEN 3 \
             ELSE 3 END"
        }
        SensitivityAlias::TombstoneSourceSpace => {
            "CASE COALESCE(t.source_sensitivity, cs_src.sensitivity) \
             WHEN 'public' THEN 0 \
             WHEN 'personal' THEN 1 \
             WHEN 'sensitive' THEN 2 \
             WHEN 'restricted' THEN 3 \
             ELSE 3 END"
        }
    }
}

/// Appends the `EffectiveScope` document filter to a SQL `WHERE` clause.
///
/// `doc_alias` must be the SQL alias for `documents` (e.g. `"d"`).
pub fn push_document_scope(
    qb: &mut QueryBuilder<Sqlite>,
    doc_alias: &str,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<()> {
    let Some(ceiling) = scope.read_ceiling() else {
        qb.push(" AND 0 = 1");
        return Ok(());
    };
    let ceiling_rank = sensitivity_rank(ceiling.as_sensitivity());

    // Chat attachments are never exposed over the hub.
    qb.push(" AND ");
    qb.push(doc_alias);
    qb.push(".owner_conversation_id IS NULL");

    // Max-sensitivity dominance: exclude if ANY containing space exceeds the
    // caller's ceiling (which also unconditionally excludes `restricted`).
    qb.push(" AND NOT EXISTS (SELECT 1 FROM document_space_memberships m_deny ");
    qb.push("JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id ");
    qb.push("WHERE m_deny.document_id = ");
    qb.push(doc_alias);
    qb.push(".id AND (");
    qb.push(sensitivity_rank_sql(SensitivityAlias::Deny));
    qb.push(") > ");
    qb.push_bind(ceiling_rank);
    qb.push(")");

    match scope.vaults() {
        VaultSelector::All => {
            if default_sensitivity > ceiling.as_sensitivity() {
                // Unfiled docs exceed the caller's ceiling; require at least
                // one space membership (already verified <= ceiling above).
                qb.push(" AND EXISTS (SELECT 1 FROM document_space_memberships m_any ");
                qb.push("WHERE m_any.document_id = ");
                qb.push(doc_alias);
                qb.push(".id)");
            }
        }
        VaultSelector::Only(allowed) => {
            if allowed.is_empty() {
                qb.push(" AND 0 = 1");
            } else {
                let vaults_json = vault_ids_json(allowed)?;
                qb.push(" AND EXISTS (SELECT 1 FROM document_space_memberships m_allow ");
                qb.push("WHERE m_allow.document_id = ");
                qb.push(doc_alias);
                qb.push(".id AND m_allow.space_id IN (SELECT value FROM json_each(");
                qb.push_bind(vaults_json);
                qb.push(")))");
            }
        }
    }

    Ok(())
}

/// Reads the monotonic `hub_scope_state.generation` counter used to invalidate
/// cached vector deny/allow sets.
pub async fn current_scope_generation(db: &Database) -> HubResult<i64> {
    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let generation: i64 = sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to read hub scope generation: {err}")))?
        .unwrap_or(0);
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
    Ok(generation)
}

/// Computes the compact **deny-set** of excluded document IDs and reads
/// `hub_scope_state.generation` inside one consistent read transaction.
pub async fn load_denied_document_ids_with_generation(
    db: &Database,
    ceiling: GrantableSensitivity,
    default_sensitivity: Sensitivity,
) -> HubResult<(i64, HashSet<String>)> {
    let ceiling_rank = sensitivity_rank(ceiling.as_sensitivity());
    let mut qb = QueryBuilder::<Sqlite>::new(
        "SELECT d.id FROM documents d WHERE d.owner_conversation_id IS NOT NULL \
         OR EXISTS (SELECT 1 FROM document_space_memberships m_deny \
                    JOIN conversation_spaces s_deny ON s_deny.id = m_deny.space_id \
                    WHERE m_deny.document_id = d.id AND (",
    );
    qb.push(sensitivity_rank_sql(SensitivityAlias::Deny));
    qb.push(") > ");
    qb.push_bind(ceiling_rank);
    qb.push(")");

    if default_sensitivity > ceiling.as_sensitivity() {
        qb.push(
            " OR NOT EXISTS (SELECT 1 FROM document_space_memberships m_any \
                             WHERE m_any.document_id = d.id)",
        );
    }

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let generation: i64 = sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to read hub scope generation: {err}")))?
        .unwrap_or(0);
    let rows =
        qb.build().fetch_all(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to load denied document ids: {err}"))
        })?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok((
        generation,
        rows.into_iter()
            .map(|row| row.get::<String, _>(0))
            .collect(),
    ))
}

/// Computes the compact **deny-set** of excluded document IDs when
/// `read_vaults == All`.
#[cfg(test)]
pub async fn load_denied_document_ids(
    db: &Database,
    ceiling: GrantableSensitivity,
    default_sensitivity: Sensitivity,
) -> HubResult<HashSet<String>> {
    load_denied_document_ids_with_generation(db, ceiling, default_sensitivity)
        .await
        .map(|(_, ids)| ids)
}

/// Loads the permitted document IDs and `hub_scope_state.generation` inside
/// one consistent read transaction when `read_vaults == Only(...)`.
pub async fn load_allowed_document_ids_with_generation(
    db: &Database,
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<(i64, HashSet<String>)> {
    let mut qb = QueryBuilder::<Sqlite>::new("SELECT d.id FROM documents d WHERE 1 = 1");
    push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;
    let generation: i64 = sqlx::query_scalar("SELECT generation FROM hub_scope_state WHERE id = 1")
        .fetch_optional(&mut *read)
        .await
        .map_err(|err| HubError::Internal(format!("failed to read hub scope generation: {err}")))?
        .unwrap_or(0);
    let rows =
        qb.build().fetch_all(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to load allowed document ids: {err}"))
        })?;
    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok((
        generation,
        rows.into_iter()
            .map(|row| row.get::<String, _>(0))
            .collect(),
    ))
}

/// Loads all `(space_id, sensitivity)` pairs for the provided document IDs on
/// an existing read connection so callers can keep one consistent snapshot.
pub async fn load_document_spaces_on(
    conn: &mut sqlx::SqliteConnection,
    document_ids: &[String],
) -> HubResult<HashMap<String, Vec<(VaultId, Sensitivity)>>> {
    if document_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids_json = serde_json::to_string(document_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize document ids: {err}")))?;

    let rows = sqlx::query(
        "SELECT m.document_id, m.space_id, s.sensitivity \
         FROM document_space_memberships m \
         JOIN conversation_spaces s ON s.id = m.space_id \
         WHERE m.document_id IN (SELECT value FROM json_each(?)) \
         ORDER BY m.document_id, m.space_id",
    )
    .bind(ids_json)
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load document spaces: {err}")))?;

    let mut map: HashMap<String, Vec<(VaultId, Sensitivity)>> = HashMap::new();
    for row in rows {
        let doc_id: String = row.get("document_id");
        let space_id_raw: String = row.get("space_id");
        let sensitivity_raw: String = row.get("sensitivity");
        let vault_id = VaultId::new(space_id_raw)
            .map_err(|err| HubError::Internal(format!("invalid space_id in database: {err}")))?;
        let sensitivity = parse_sensitivity(&sensitivity_raw)?;
        map.entry(doc_id).or_default().push((vault_id, sensitivity));
    }
    Ok(map)
}

/// Who the documents of a page came from. A `document_provenance` row that
/// could not be read is kept as its error, so that a document with a damaged
/// row never passes for one of the owner's own.
pub struct PageProvenance {
    by_document: HashMap<String, HubResult<Provenance>>,
}

impl PageProvenance {
    /// The provenance of one document, created at `created_at`. A document
    /// without a row predates provenance and is the owner's.
    pub fn of(
        &self,
        document_id: &str,
        instance_id: &InstanceId,
        created_at: &str,
    ) -> HubResult<Provenance> {
        match self.by_document.get(document_id) {
            Some(recorded) => recorded.clone(),
            None => Ok(Provenance {
                instance: instance_id.clone(),
                client: None,
                trust: Trust::Owner,
                observed_at: required_timestamp("created_at", created_at)?,
            }),
        }
    }
}

/// Loads `document_provenance` rows for the given document IDs on an existing
/// read connection so callers can keep one consistent snapshot.
pub async fn load_document_provenance_on(
    conn: &mut sqlx::SqliteConnection,
    document_ids: &[String],
) -> HubResult<PageProvenance> {
    if document_ids.is_empty() {
        return Ok(PageProvenance {
            by_document: HashMap::new(),
        });
    }
    let ids_json = serde_json::to_string(document_ids)
        .map_err(|err| HubError::Internal(format!("failed to serialize document ids: {err}")))?;

    let rows = sqlx::query(
        "SELECT document_id, instance_id, client_id, trust, observed_at \
         FROM document_provenance \
         WHERE document_id IN (SELECT value FROM json_each(?))",
    )
    .bind(ids_json)
    .fetch_all(&mut *conn)
    .await
    .map_err(|err| HubError::Internal(format!("failed to load document provenance: {err}")))?;

    Ok(PageProvenance {
        by_document: rows
            .iter()
            .map(|row| (row.get("document_id"), row_to_provenance(row)))
            .collect(),
    })
}

fn row_to_provenance(row: &SqliteRow) -> HubResult<Provenance> {
    let instance_raw: String = row.get("instance_id");
    let client_raw: Option<String> = row.get("client_id");
    let trust_raw: String = row.get("trust");
    let observed_raw: String = row.get("observed_at");
    Ok(Provenance {
        instance: InstanceId::new(instance_raw)
            .map_err(|err| HubError::Internal(format!("invalid instance_id in database: {err}")))?,
        client: client_raw
            .map(ClientId::new)
            .transpose()
            .map_err(|err| HubError::Internal(format!("invalid client_id in database: {err}")))?,
        trust: parse_trust(&trust_raw)?,
        observed_at: required_timestamp("observed_at", &observed_raw)?,
    })
}
