//! Thin command implementations backing `plugin:memory` (zero `sqlx`, zero `Container`).

use crate::features::memory::dto::{
    MemoryBulkCommandRequestDto, MemoryBulkCommandResultDto, MemoryCatalogPageDto,
    MemoryCatalogRequestDto, MemoryCommandRequestDto, MemoryCreateRequestDto, MemoryDetailDto,
    MemoryMutationResultDto, MemorySummaryCountsDto,
};
use crate::infrastructure::persistence::repositories::memory_page;
use lattice_core::application::ports::{HubSpokeTriggerPort, MemoryRevisionForwardKind};
use lattice_core::domain::knowledge_command::{KnowledgeCommand, KnowledgeKind, KnowledgeScope};
use lattice_core::domain::memory_catalog::{
    MemoryBulkAction, MemoryCatalogCursor, MemoryCatalogQuery, MemoryLifecycleFilter,
    MemoryOriginKind, MemoryScopeFilter, DEFAULT_MEMORY_CATALOG_PAGE_SIZE,
    MAX_MEMORY_CATALOG_PAGE_SIZE, MEMORY_BULK_TX_BATCH_SIZE,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::ipc::ApiError;
use lattice_core::shared::persistence::Database;
use std::collections::HashSet;
use std::str::FromStr;

pub async fn memory_list_catalog_impl(
    db: &Database,
    request: Option<MemoryCatalogRequestDto>,
) -> Result<MemoryCatalogPageDto> {
    let req = request.unwrap_or_default();
    let lifecycle = match req.lifecycle.as_deref() {
        Some(raw) if !raw.trim().is_empty() => MemoryLifecycleFilter::from_str(raw)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?,
        _ => MemoryLifecycleFilter::Active,
    };
    let scope = match req.scope.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            MemoryScopeFilter::from_str(raw).map_err(|e| AppError::InvalidInput(e.to_string()))?
        }
        _ => MemoryScopeFilter::All,
    };
    let kinds = req
        .kinds
        .unwrap_or_default()
        .into_iter()
        .map(|k| KnowledgeKind::from_str(&k).map_err(|e| AppError::InvalidInput(e.to_string())))
        .collect::<Result<Vec<_>>>()?;
    let origins = req
        .origins
        .unwrap_or_default()
        .into_iter()
        .map(|o| MemoryOriginKind::from_str(&o).map_err(|e| AppError::InvalidInput(e.to_string())))
        .collect::<Result<Vec<_>>>()?;
    let cursor = match req
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(
            MemoryCatalogCursor::decode(raw).map_err(|e| AppError::InvalidInput(e.to_string()))?,
        ),
        None => None,
    };
    let page_size = req
        .page_size
        .unwrap_or(DEFAULT_MEMORY_CATALOG_PAGE_SIZE)
        .clamp(1, MAX_MEMORY_CATALOG_PAGE_SIZE);

    let query = MemoryCatalogQuery {
        text: req.text,
        lifecycle,
        scope,
        space_id: req.space_id,
        kinds,
        origins,
        cursor,
        page_size,
    };
    let page = memory_page::list_catalog(db, &query).await?;
    Ok(page.into())
}

pub async fn memory_get_summary_counts_impl(db: &Database) -> Result<MemorySummaryCountsDto> {
    let counts = memory_page::get_summary_counts(db).await?;
    Ok(counts.into())
}

pub async fn memory_get_detail_impl(db: &Database, memory_id: String) -> Result<MemoryDetailDto> {
    let trimmed = memory_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Memory ID is required".into()));
    }
    let detail = memory_page::get_detail(db, trimmed).await?;
    Ok(detail.into())
}

pub async fn memory_create_impl(
    db: &Database,
    hub: &dyn HubSpokeTriggerPort,
    request: MemoryCreateRequestDto,
) -> Result<MemoryMutationResultDto> {
    let kind = KnowledgeKind::from_str(&request.kind)
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let scope = parse_target_scope(&request.scope, request.space_id.as_deref(), false)?;
    let item_id = memory_page::create_standalone_memory(
        db,
        &request.text,
        kind,
        &scope,
        request.valid_from.as_deref(),
        request.valid_until.as_deref(),
    )
    .await?;
    hub.on_memory_committed(&item_id).await;
    Ok(MemoryMutationResultDto { item_id })
}

pub async fn memory_apply_command_impl(
    db: &Database,
    hub: &dyn HubSpokeTriggerPort,
    request: MemoryCommandRequestDto,
) -> Result<MemoryMutationResultDto> {
    let memory_id = request.memory_id.trim().to_owned();
    if memory_id.is_empty() {
        return Err(AppError::InvalidInput("Memory ID is required".into()));
    }
    let cmd = match request.action.trim() {
        "correct" => {
            let text = request.text.unwrap_or_default();
            KnowledgeCommand::Correct {
                memory_id,
                text,
                valid_from: request.valid_from,
                valid_until: request.valid_until,
            }
        }
        "scope" => {
            let scope_raw = request
                .scope
                .as_deref()
                .ok_or_else(|| AppError::InvalidInput("Scope is required".into()))?;
            let scope = parse_target_scope(scope_raw, request.space_id.as_deref(), true)?;
            KnowledgeCommand::SetScope { memory_id, scope }
        }
        "dates" => KnowledgeCommand::SetDates {
            memory_id,
            valid_from: request.valid_from,
            valid_until: request.valid_until,
        },
        "verify" => KnowledgeCommand::Verify { memory_id },
        "forget" => KnowledgeCommand::Forget { memory_id },
        "restore" => KnowledgeCommand::Restore { memory_id },
        other => {
            return Err(AppError::InvalidInput(format!(
                "Unknown memory action '{other}'"
            )));
        }
    };

    let item_id = memory_page::apply_global_command(db, &cmd).await?;
    match &cmd {
        KnowledgeCommand::Correct {
            memory_id, text, ..
        } => {
            hub.on_memory_revised(
                memory_id,
                MemoryRevisionForwardKind::Correct,
                Some(&item_id),
                Some(text.trim()),
            )
            .await;
        }
        KnowledgeCommand::Forget { memory_id } => {
            hub.on_memory_revised(memory_id, MemoryRevisionForwardKind::Forget, None, None)
                .await;
        }
        KnowledgeCommand::Verify { memory_id } => {
            hub.on_memory_revised(memory_id, MemoryRevisionForwardKind::Verify, None, None)
                .await;
        }
        // Scope, dates and restores stay on this device, as they do in a chat.
        _ => {}
    }
    Ok(MemoryMutationResultDto { item_id })
}

pub async fn memory_bulk_command_impl(
    db: &Database,
    hub: &dyn HubSpokeTriggerPort,
    request: MemoryBulkCommandRequestDto,
) -> Result<MemoryBulkCommandResultDto> {
    let action = match request.action.trim() {
        "verify" => MemoryBulkAction::Verify,
        "forget" => MemoryBulkAction::Forget,
        "restore" => MemoryBulkAction::Restore,
        "scope" => {
            let scope_raw = request
                .scope
                .as_deref()
                .ok_or_else(|| AppError::InvalidInput("Scope is required".into()))?;
            let scope = parse_target_scope(scope_raw, request.space_id.as_deref(), true)?;
            MemoryBulkAction::SetScope { scope }
        }
        other => {
            return Err(AppError::InvalidInput(format!(
                "Unknown bulk memory action '{other}'"
            )));
        }
    };

    let mut seen = HashSet::new();
    let ids: Vec<String> = request
        .memory_ids
        .into_iter()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && seen.insert(id.clone()))
        .collect();
    if ids.is_empty() {
        return Err(AppError::InvalidInput("Select at least one memory".into()));
    }

    let forward = match action {
        MemoryBulkAction::Forget => Some(MemoryRevisionForwardKind::Forget),
        MemoryBulkAction::Verify => Some(MemoryRevisionForwardKind::Verify),
        MemoryBulkAction::Restore | MemoryBulkAction::SetScope { .. } => None,
    };
    let mut updated_count: u32 = 0;
    let mut skipped_ids = Vec::new();
    let mut failure = None;
    for (index, batch) in ids.chunks(MEMORY_BULK_TX_BATCH_SIZE).enumerate() {
        let outcome = match memory_page::apply_bulk_batch(db, batch, &action).await {
            Ok(outcome) => outcome,
            Err(error) if index == 0 => return Err(error),
            Err(error) => {
                failure = Some(sanitized_bulk_failure(error));
                break;
            }
        };
        // The Hub hears about each batch once it is committed, so a later batch
        // that fails cannot leave these changes unsent.
        if let Some(kind) = forward {
            for id in &outcome.updated_ids {
                hub.on_memory_revised(id, kind, None, None).await;
            }
        }
        updated_count = updated_count
            .saturating_add(u32::try_from(outcome.updated_ids.len()).unwrap_or(u32::MAX));
        skipped_ids.extend(outcome.skipped_ids);
    }
    Ok(MemoryBulkCommandResultDto {
        updated_count,
        skipped_ids,
        failure,
    })
}

fn sanitized_bulk_failure(error: AppError) -> String {
    let api = ApiError::from(error);
    let Some(detail) = api.details.as_deref().map(str::trim) else {
        return api.message;
    };
    if detail.is_empty() || api.message.contains(detail) {
        return api.message;
    }
    format!("{}: {detail}", api.message)
}

fn parse_target_scope(
    raw: &str,
    space_id: Option<&str>,
    allow_conversation: bool,
) -> Result<KnowledgeScope> {
    match raw.trim() {
        "personal" => Ok(KnowledgeScope::Personal),
        "space" => {
            let sid = space_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::InvalidInput("Space ID is required for space scope".into())
                })?;
            Ok(KnowledgeScope::Space(sid.to_owned()))
        }
        "conversation" if allow_conversation => Ok(KnowledgeScope::Conversation),
        other => Err(AppError::InvalidInput(format!(
            "Unsupported memory scope '{other}'"
        ))),
    }
}
