//! The `git-review` Tauri plugin (design §9.2).
//!
//! Every command is a thin edge: it turns what the page sent into domain values
//! (a path is a `RepoPath` or it is refused; an id is a domain id or it is
//! refused), asks the service, and hands the answer back. Git work runs on the
//! blocking pool inside the service, never on the command's own task.
//!
//! Commands are grouped by topic: reviews and their rounds (`reviews`), a
//! round's files and diffs (`files`), filters and settings (`presets`).

mod args;
mod files;
mod presets;
mod reviews;

pub use files::*;
pub use presets::*;
pub use reviews::*;

use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("git-review")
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
            git_review_files,
            git_review_file_diff,
            git_review_file_at,
            git_review_set_viewed,
            git_review_presets,
            git_review_save_preset,
            git_review_delete_preset,
            git_review_reorder_presets,
            git_review_repository_settings,
            git_review_set_repository_settings
        ])
        .build()
}
