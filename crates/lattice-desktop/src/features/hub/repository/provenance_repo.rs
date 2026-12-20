//! Server-side evidence trust resolution strictly under `EffectiveScope`.
//!
//! Fails closed to [`Trust::Untrusted`] whenever:
//! - `evidence` is empty,
//! - any referenced document or passage does not exist or lies outside `scope`,
//! - a passage ID does not belong to the cited `document_id`,
//! - a web-sourced document (`source_type = 'web'`) lacks an explicit `owner`
//!   provenance row, or
//! - any resolved provenance record carries [`Trust::Untrusted`].
//!
//! Otherwise returns the lowest (most conservative) trust across all citations
//! (`Untrusted < Client < Owner`).

use super::scope_sql::push_document_scope;
use crate::features::hub::scope::parse_trust;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{EvidenceRef, HubError, HubResult, Sensitivity, Trust};
use lattice_hub::policy::EffectiveScope;
use sqlx::{QueryBuilder, Row, Sqlite};

const fn trust_rank(trust: Trust) -> u8 {
    match trust {
        Trust::Untrusted => 0,
        Trust::Client => 1,
        Trust::Owner => 2,
    }
}

/// Resolves the conservative [`Trust`] of `evidence` under `scope` in a single
/// SQLite read transaction.
pub async fn resolve_evidence_trust(
    db: &Database,
    evidence: &[EvidenceRef],
    scope: &EffectiveScope,
    default_sensitivity: Sensitivity,
) -> HubResult<Trust> {
    if evidence.is_empty() {
        return Ok(Trust::Untrusted);
    }
    if scope.read_ceiling().is_none() {
        return Ok(Trust::Untrusted);
    }

    let mut read = db
        .begin_read()
        .await
        .map_err(|err| HubError::Internal(format!("failed to begin read tx: {err}")))?;

    let mut min_trust = Trust::Owner;
    for citation in evidence {
        let doc_id = citation.document_id.trim();
        if doc_id.is_empty() {
            read.commit()
                .await
                .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
            return Ok(Trust::Untrusted);
        }

        let mut qb = QueryBuilder::<Sqlite>::new(
            "SELECT d.source_type, p.trust \
             FROM documents d \
             LEFT JOIN document_provenance p ON p.document_id = d.id \
             WHERE d.id = ",
        );
        qb.push_bind(doc_id.to_owned());
        push_document_scope(&mut qb, "d", scope, default_sensitivity)?;

        if let Some(ref passage_id) = citation.passage_id {
            qb.push(
                " AND EXISTS (SELECT 1 FROM document_chunks c \
                  WHERE c.id = ",
            );
            qb.push_bind(passage_id.as_str().to_owned());
            qb.push(" AND c.document_id = d.id)");
        }
        qb.push(" LIMIT 1");

        let row = qb.build().fetch_optional(&mut *read).await.map_err(|err| {
            HubError::Internal(format!("failed to resolve evidence provenance: {err}"))
        })?;

        let Some(row) = row else {
            // Missing or out-of-scope document/passage fails closed.
            read.commit()
                .await
                .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;
            return Ok(Trust::Untrusted);
        };

        let trust_raw: Option<String> = row.get("trust");
        let source_type: Option<String> = row.get("source_type");
        let resolved = match trust_raw.as_deref() {
            // Missing explicit provenance (including web/third-party documents
            // without an owner-attested provenance row) fails closed.
            None => Trust::Untrusted,
            Some(raw) => {
                let trust = parse_trust(raw)?;
                if source_type.as_deref() == Some("web") && trust != Trust::Owner {
                    Trust::Untrusted
                } else {
                    trust
                }
            }
        };

        if trust_rank(resolved) < trust_rank(min_trust) {
            min_trust = resolved;
        }
        if min_trust == Trust::Untrusted {
            break;
        }
    }

    read.commit()
        .await
        .map_err(|err| HubError::Internal(format!("failed to commit read tx: {err}")))?;

    Ok(min_trust)
}
