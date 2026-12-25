//! Thin command handlers backing the `hub` Tauri plugin (zero `sqlx`).

use crate::features::hub::dto::{HubProposalDecisionDto, HubProposalPageDto};
use crate::features::hub::repository::proposal_store;
use crate::interfaces::di::Container;
use lattice_core::shared::error::{AppError, Result};
use lattice_hub::domain::HubError;

fn is_busy_database_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("database is locked")
        || lower.contains("database is busy")
        || lower.contains("sqlite_busy")
        || lower.contains("pool timed out")
}

fn map_hub_err(err: HubError) -> AppError {
    match err {
        HubError::NotFound => AppError::NotFound("Hub proposal not found".into()),
        HubError::BlobNotFound => AppError::NotFound("Hub blob not found".into()),
        HubError::InvalidQuery(msg) => AppError::InvalidInput(msg),
        HubError::InvalidCursor => AppError::InvalidInput("Invalid proposal cursor".into()),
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
    container: &Container,
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Result<HubProposalPageDto> {
    proposal_store::list_proposals_page(
        container.database(),
        state.as_deref(),
        limit,
        cursor.as_deref(),
    )
    .await
    .map_err(map_hub_err)
}

pub async fn hub_accept_proposal_impl(
    container: &Container,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::accept_proposal(container.database(), &proposal_id)
        .await
        .map_err(map_hub_err)
}

pub async fn hub_reject_proposal_impl(
    container: &Container,
    proposal_id: String,
) -> Result<HubProposalDecisionDto> {
    proposal_store::reject_proposal(container.database(), &proposal_id)
        .await
        .map_err(map_hub_err)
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
