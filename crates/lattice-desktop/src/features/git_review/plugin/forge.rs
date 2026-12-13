//! Code hosts, and reviews of pull and merge requests: reading
//! (design §11.10). Each command is a thin edge over the service: what the
//! page sent is turned into domain values, or refused in the domain's words.
//! A host's token comes in through `git_review_save_forge_host` and goes
//! nowhere but the keychain.

use super::args;
use crate::features::git_review::forge::OpenTarget;
use crate::interfaces::di::Container;
use lattice_core::application::contracts::git_review::{
    ChangeRequestDto, ChangeRequestQueryDto, ChangeRequestRefDto, ChangeRequestSummaryDto,
    ForgeHostDto, ForgeKindDto, ForgeProjectDto, ForgeUserDto, GitReviewDto, SyncOutcomeDto,
    TimelineDto,
};
use lattice_core::domain::git_review::{ChangeRequestRef, ForgeKind};
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::AppError;
use tauri::State;

/// The code hosts: those the person added, and github.com and gitlab.com
/// when they haven't, ready to connect.
#[tauri::command]
#[specta::specta]
pub async fn git_review_forge_hosts(
    container: State<'_, Container>,
) -> Result<Vec<ForgeHostDto>, ApiError> {
    Ok(container.git_review().forge().hosts().await?)
}

/// Saves a host and, when one is given, its token, which goes to the
/// keychain and is never sent back. `api_base` left out is the default
/// address of the host's kind; `read_only` left out keeps what the host had.
#[tauri::command]
#[specta::specta]
pub async fn git_review_save_forge_host(
    host: String,
    kind: ForgeKindDto,
    api_base: Option<String>,
    aliases: Vec<String>,
    token: Option<String>,
    read_only: Option<bool>,
    container: State<'_, Container>,
) -> Result<ForgeHostDto, ApiError> {
    Ok(container
        .git_review()
        .forge()
        .save_host(
            &host,
            ForgeKind::from(kind),
            api_base,
            aliases,
            token,
            read_only,
        )
        .await?)
}

/// Removes a host and deletes its token.
#[tauri::command]
#[specta::specta]
pub async fn git_review_remove_forge_host(
    host: String,
    container: State<'_, Container>,
) -> Result<(), ApiError> {
    Ok(container.git_review().forge().remove_host(&host).await?)
}

/// Asks the host who its token belongs to.
#[tauri::command]
#[specta::specta]
pub async fn git_review_test_forge_host(
    host: String,
    container: State<'_, Container>,
) -> Result<ForgeUserDto, ApiError> {
    Ok(container.git_review().forge().test_host(&host).await?)
}

/// The projects the repository at `root`'s remotes name on hosts the person
/// added.
#[tauri::command]
#[specta::specta]
pub async fn git_review_forge_projects(
    root: String,
    container: State<'_, Container>,
) -> Result<Vec<ForgeProjectDto>, ApiError> {
    Ok(container.git_review().forge().projects(&root).await?)
}

/// A project's change requests that satisfy `query`.
#[tauri::command]
#[specta::specta]
pub async fn git_review_list_change_requests(
    project: ForgeProjectDto,
    query: ChangeRequestQueryDto,
    container: State<'_, Container>,
) -> Result<Vec<ChangeRequestSummaryDto>, ApiError> {
    Ok(container
        .git_review()
        .forge()
        .list_change_requests(&project, query)
        .await?)
}

/// Opens a pull or merge request as a review, by its web address (`url`) or
/// by which one it is (`change_request`). A request that already has a review
/// opens that one. `root` is the folder it is opened from: it becomes the
/// review's folder when it is a clone of the request's project.
#[tauri::command]
#[specta::specta]
pub async fn git_review_open_change_request(
    url: Option<String>,
    change_request: Option<ChangeRequestRefDto>,
    root: Option<String>,
    container: State<'_, Container>,
) -> Result<GitReviewDto, ApiError> {
    let target = match (url, change_request) {
        (_, Some(request)) => OpenTarget::Ref(ChangeRequestRef::try_from(&request)?),
        (Some(url), None) if !url.trim().is_empty() => OpenTarget::Url(url),
        _ => {
            return Err(AppError::InvalidInput(
                "Give the address of a pull or merge request, or which one it is.".to_owned(),
            )
            .into())
        }
    };
    let root = root.filter(|root| !root.trim().is_empty());
    Ok(container
        .git_review()
        .forge()
        .open_change_request(target, root.as_deref())
        .await?)
}

/// The change request a review is of, as the last sync read it.
#[tauri::command]
#[specta::specta]
pub async fn git_review_change_request(
    review_id: String,
    container: State<'_, Container>,
) -> Result<ChangeRequestDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().forge().change_request(&id).await?)
}

/// The change request's conversation, oldest first.
#[tauri::command]
#[specta::specta]
pub async fn git_review_timeline(
    review_id: String,
    container: State<'_, Container>,
) -> Result<TimelineDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().forge().timeline(&id).await?)
}

/// Asks the host what is new and writes it down: threads, replies, the
/// request itself. Makes no round.
#[tauri::command]
#[specta::specta]
pub async fn git_review_sync_forge(
    review_id: String,
    container: State<'_, Container>,
) -> Result<SyncOutcomeDto, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container.git_review().forge().sync(&id).await?)
}

/// A picture a description points at, fetched by the backend, as a data URL.
#[tauri::command]
#[specta::specta]
pub async fn git_review_load_remote_image(
    review_id: String,
    url: String,
    container: State<'_, Container>,
) -> Result<String, ApiError> {
    let id = args::review_id(&review_id)?;
    Ok(container
        .git_review()
        .forge()
        .load_remote_image(&id, &url)
        .await?)
}
