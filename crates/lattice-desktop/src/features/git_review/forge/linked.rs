//! A review of a change request, read with what makes it one.

use super::refusals::not_linked;
use crate::features::git_review::errors::review_not_found;
use crate::features::git_review::repository::{self, LinkRecord, ReviewRecord, SnapshotRecord};
use crate::features::git_review::service::GitReviewService;
use lattice_core::domain::git_review::{ChangeRequestRef, ComparisonSpec, ReviewId};
use lattice_core::shared::Result;

/// A linked review with its latest round and its link.
pub struct Linked {
    pub review: ReviewRecord,
    pub latest: SnapshotRecord,
    pub cr: ChangeRequestRef,
    pub link: LinkRecord,
}

impl GitReviewService {
    /// The review `id`, which must be of a change request.
    pub(in crate::features::git_review) async fn linked_review(
        &self,
        id: &ReviewId,
    ) -> Result<Linked> {
        let (review, latest) = repository::review_with_latest(&self.database, id)
            .await?
            .ok_or_else(review_not_found)?;
        let ComparisonSpec::ChangeRequest(cr) = review.comparison.clone() else {
            return Err(not_linked());
        };
        let link = repository::link(&self.database, id, &cr)
            .await?
            .ok_or_else(not_linked)?;
        Ok(Linked {
            review,
            latest,
            cr,
            link,
        })
    }
}
