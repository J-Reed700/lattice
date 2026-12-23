//! The `git-review` Tauri plugin (design §9.2).
//!
//! Every command is a thin edge: it turns what the page sent into domain values
//! (a path is a `RepoPath` or it is refused; an id is a domain id or it is
//! refused), asks the service, and hands the answer back. Git work runs on the
//! blocking pool inside the service, never on the command's own task.
//!
//! Commands are grouped by topic: reviews and their rounds (`reviews`), a
//! round's files and diffs (`files`), filters and settings (`presets`),
//! discussions, round interdiff and the repository watch (`discussions`),
//! and a review's chat: binding a thread, the handoff and the export (`chat`).

mod args;
mod chat;
mod discussions;
mod files;
mod forge;
mod forge_publish;
mod lenses;
mod pass;
mod presets;
mod reviews;

pub use chat::*;
pub use discussions::*;
pub use files::*;
pub use forge::*;
pub use forge_publish::*;
pub use lenses::*;
pub use pass::*;
pub use presets::*;
pub use reviews::*;

use crate::interfaces::di::Container;
use lattice_core::application::ports::llm_port::ModelRequirements;
use lattice_core::domain::git_review::CommentId;
use lattice_core::shared::AppError;
use std::sync::Arc;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

/// The comment ids the page sent, or a refusal of the first that is none.
fn parse_comments(values: &[String]) -> Result<Vec<CommentId>, AppError> {
    values.iter().map(|value| parse_comment(value)).collect()
}

fn parse_comment(value: &str) -> Result<CommentId, AppError> {
    Ok(CommentId::parse(value)?)
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("git-review")
        .setup(|app, _api| {
            // The service is built before the app exists; from here on what
            // changes in a review reaches every window.
            let container = app.state::<Container>().inner().clone();
            container
                .git_review()
                .set_events(super::events::app_events(app.clone()));
            // A review pass reads with the model its chat runs on. Registration
            // settles a pass the last process left running, then resumes it.
            let models = container.clone();
            let load_llm: super::pass::PassModelLoader =
                Arc::new(move |conversation_id: String| {
                    let models = models.clone();
                    Box::pin(async move {
                        models
                            .chat_llm_for(&conversation_id, None, ModelRequirements::default())
                            .await
                    })
                });
            let pass = container
                .git_review()
                .enable_pass(Arc::clone(container.jobs()), load_llm);
            tauri::async_runtime::block_on(container.jobs().register_all(vec![pass]));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            git_review_open_repository,
            git_review_list_refs,
            git_review_list_commits,
            git_review_create,
            git_review_list,
            git_review_get,
            git_review_set_comparison,
            git_review_refresh,
            git_review_rename,
            git_review_set_state,
            git_review_delete,
            git_review_set_lens,
            git_review_lenses,
            git_review_save_lens,
            git_review_delete_lens,
            git_review_read_rubric_file,
            git_review_files,
            git_review_file_diff,
            git_review_file_at,
            git_review_set_viewed,
            git_review_presets,
            git_review_save_preset,
            git_review_delete_preset,
            git_review_reorder_presets,
            git_review_repository_settings,
            git_review_set_repository_settings,
            git_review_discussions,
            git_review_add_discussion,
            git_review_add_comment,
            git_review_edit_comment,
            git_review_delete_comment,
            git_review_set_discussion_state,
            git_review_accept_drafts,
            git_review_dismiss_drafts,
            git_review_interdiff,
            git_review_watch,
            git_review_unwatch,
            git_review_bind_conversation,
            git_review_compose_handoff,
            git_review_mark_sent,
            git_review_compose_ai_pass,
            git_review_export_markdown,
            git_review_start_ai_pass,
            git_review_cancel_ai_pass,
            git_review_forge_hosts,
            git_review_save_forge_host,
            git_review_remove_forge_host,
            git_review_test_forge_host,
            git_review_forge_projects,
            git_review_list_change_requests,
            git_review_open_change_request,
            git_review_change_request,
            git_review_timeline,
            git_review_sync_forge,
            git_review_load_remote_image,
            git_review_set_publish_mode,
            git_review_comment_now,
            git_review_submit_forge_review,
            git_review_set_forge_resolved,
            git_review_post_timeline_comment
        ])
        .build()
}
