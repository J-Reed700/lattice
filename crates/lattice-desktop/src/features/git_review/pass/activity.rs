//! The passes in flight, for the activity view.

use super::job::{PassRequest, KIND};
use crate::features::git_review::service::GitReviewService;
use async_trait::async_trait;
use lattice_core::application::ports::{
    ActivityItem, ActivityProgress, ActivitySource, ActivityTarget,
};
use lattice_core::shared::runtime::jobs::JobRecord;
use lattice_core::shared::Result;

/// "Reviewing “Add the strip” with AI", with how many files are read, and the
/// chat it writes its drafts for.
fn item(job: &JobRecord) -> ActivityItem {
    let request: Option<PassRequest> = serde_json::from_value(job.requested.clone()).ok();
    let title = request.as_ref().map_or_else(
        || "a review".to_owned(),
        |request| format!("“{}”", request.review_title),
    );
    let item = ActivityItem::of_job(job, format!("Reviewing {title} with AI"))
        .subject(title)
        .queue(KIND)
        .progress(Some(ActivityProgress::of(
            u64::from(job.progress_current),
            u64::from(job.progress_total),
            "files",
        )));
    match request {
        Some(request) => item.target(ActivityTarget::Conversation {
            conversation: request.conversation_id,
        }),
        None => item,
    }
}

#[async_trait]
impl ActivitySource for GitReviewService {
    async fn activity(&self) -> Result<Vec<ActivityItem>> {
        let Some(jobs) = self.pass.jobs() else {
            return Ok(Vec::new());
        };
        let live = jobs.store().live(KIND).await?;
        Ok(live.iter().map(item).collect())
    }
}
