//! Modular command handlers backing `plugin:hub` (zero `sqlx`).

pub mod audit;
pub mod clients;
pub mod host_spoke;
pub mod vaults;

use crate::features::hub::dto::{
    HubBulkAcceptProposalsDto, HubProposalDecisionDto, HubProposalPageDto,
};
use crate::features::hub::repository::{control_store, proposal_store};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::HubError;

fn is_busy_database_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("database is locked")
        || lower.contains("database is busy")
        || lower.contains("sqlite_busy")
        || lower.contains("pool timed out")
}

pub(crate) fn map_hub_err(err: HubError) -> AppError {
    match err {
        HubError::NotFound => AppError::NotFound("Hub resource not found".into()),
        HubError::BlobNotFound => AppError::NotFound("Hub blob not found".into()),
        HubError::InvalidQuery(msg) => AppError::InvalidInput(msg),
        HubError::InvalidCursor => AppError::InvalidInput("Invalid pagination cursor".into()),
        HubError::DigestMismatch | HubError::PayloadTooLarge { .. } => {
            AppError::InvalidInput(err.to_string())
        }
        HubError::Denied(denied) => AppError::PermissionDenied(denied.to_string()),
        HubError::QuotaExceeded | HubError::FeatureDisabled | HubError::TimedOut => {
            AppError::ServiceNotAvailable(err.to_string())
        }
        // Proposal store operations wrap SQLite failures in `HubError::Internal`;
        // routing through `AppError::Database*` ensures `ApiError::from` runs
        // `sanitize_database_error` and classifies SQLite busy errors properly.
        HubError::Internal(msg) => {
            if is_busy_database_message(&msg) {
                AppError::DatabaseBusy(msg)
            } else {
                AppError::Database(msg)
            }
        }
    }
}

pub async fn hub_list_proposals_impl(
    db: &Database,
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Result<HubProposalPageDto> {
    proposal_store::list_proposals_page(db, state.as_deref(), limit, cursor.as_deref())
        .await
        .map_err(map_hub_err)
}

pub async fn hub_pending_proposal_count_impl(db: &Database) -> Result<u32> {
    control_store::count_pending_proposals(db)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_accept_proposal_impl(
    db: &Database,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::accept_proposal(db, &proposal_id)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_reject_proposal_impl(
    db: &Database,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::reject_proposal(db, &proposal_id)
        .await
        .map_err(map_hub_err)
}

/// Bulk-accepts only pending proposals with `provenance.trust == 'owner'` and
/// non-untrusted evidence. Untrusted or external-client proposals are never
/// bulk-accepted.
pub async fn hub_accept_owner_proposals_impl(db: &Database) -> Result<HubBulkAcceptProposalsDto> {
    let ids = control_store::list_owner_pending_proposal_ids(db)
        .await
        .map_err(map_hub_err)?;
    let mut accepted_count: u32 = 0;
    let mut skipped_count: u32 = 0;
    for id in ids {
        match proposal_store::accept_proposal(db, &id).await {
            Ok(decision) if !decision.already_decided => {
                accepted_count = accepted_count.saturating_add(1);
            }
            Ok(_) => {
                skipped_count = skipped_count.saturating_add(1);
            }
            Err(error) => {
                tracing::warn!(%error, proposal_id = %id, "Could not accept a memory proposal");
                skipped_count = skipped_count.saturating_add(1);
            }
        }
    }
    Ok(HubBulkAcceptProposalsDto {
        accepted_count,
        skipped_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::shared::ipc::{ApiError, ErrorCode};

    #[test]
    fn map_hub_err_sanitizes_database_errors_and_maps_busy() {
        let schema_err = ApiError::from(map_hub_err(HubError::Internal(
            "failed to list hub proposals: no such table: hub_proposals".into(),
        )));
        assert_eq!(schema_err.code, ErrorCode::DatabaseError);
        let details = schema_err.details.as_deref().unwrap_or_default();
        assert!(
            !details.contains("hub_proposals"),
            "schema detail leaked: {details}"
        );

        let busy_err = ApiError::from(map_hub_err(HubError::Internal(
            "failed to begin write tx: database is locked".into(),
        )));
        assert_eq!(busy_err.code, ErrorCode::DatabaseBusy);
    }
}
