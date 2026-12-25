//! Specta-exported DTOs for the global Memory Workspace (`plugin:memory`).

use crate::infrastructure::persistence::repositories::memory_page::{
    MemoryCatalogItemRecord, MemoryCatalogPage, MemoryDetailRecord, MemoryEvidenceRecord,
    MemoryRevisionRecord, MemorySpaceCountRecord, MemorySummaryCountsRecord,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCatalogRequestDto {
    pub text: Option<String>,
    /// `active` | `needs_verification` | `expiring_soon` | `scheduled` | `expired` | `forgotten` | `superseded` | `archived` | `all`
    pub lifecycle: Option<String>,
    /// `all` | `personal` | `space` | `conversation` | `folder` | `course`
    pub scope: Option<String>,
    pub space_id: Option<String>,
    pub kinds: Option<Vec<String>>,
    /// `manual` | `chat_extracted` | `hub_proposed` | `hub_pulled`
    pub origins: Option<Vec<String>>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCatalogEvidenceDto {
    pub message_id: String,
    pub sequence: i64,
    pub role: String,
    pub purpose: String,
    pub start_byte: u32,
    pub end_byte: u32,
    pub text: Option<String>,
}

impl From<MemoryEvidenceRecord> for MemoryCatalogEvidenceDto {
    fn from(r: MemoryEvidenceRecord) -> Self {
        Self {
            message_id: r.message_id,
            sequence: r.sequence,
            role: r.role,
            purpose: r.purpose,
            start_byte: r.start_byte,
            end_byte: r.end_byte,
            text: r.text,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCatalogItemDto {
    pub id: String,
    pub conversation_id: String,
    pub conversation_title: String,
    pub is_system_ledger: bool,
    pub label: String,
    pub kind: String,
    pub state: String,
    pub scope: String,
    pub space_id: Option<String>,
    pub space_name: Option<String>,
    pub space_sensitivity: String,
    pub origin: String,
    pub learned_at: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub verified_at: Option<String>,
    pub forgotten: bool,
    pub superseded_by: Option<String>,
    pub evidence: Vec<MemoryCatalogEvidenceDto>,
}

impl From<MemoryCatalogItemRecord> for MemoryCatalogItemDto {
    fn from(r: MemoryCatalogItemRecord) -> Self {
        Self {
            id: r.id,
            conversation_id: r.conversation_id,
            conversation_title: r.conversation_title,
            is_system_ledger: r.is_system_ledger,
            label: r.label,
            kind: r.kind,
            state: r.state,
            scope: r.scope,
            space_id: r.space_id,
            space_name: r.space_name,
            space_sensitivity: r.space_sensitivity,
            origin: r.origin.as_str().to_owned(),
            learned_at: r.learned_at,
            valid_from: r.valid_from,
            valid_until: r.valid_until,
            verified_at: r.verified_at,
            forgotten: r.forgotten,
            superseded_by: r.superseded_by,
            evidence: r.evidence.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCatalogPageDto {
    pub items: Vec<MemoryCatalogItemDto>,
    pub next_cursor: Option<String>,
}

impl From<MemoryCatalogPage> for MemoryCatalogPageDto {
    fn from(page: MemoryCatalogPage) -> Self {
        Self {
            items: page.items.into_iter().map(Into::into).collect(),
            next_cursor: page.next_cursor,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRevisionDto {
    pub id: String,
    pub label: String,
    pub state: String,
    pub learned_at: String,
    pub superseded_by: Option<String>,
}

impl From<MemoryRevisionRecord> for MemoryRevisionDto {
    fn from(r: MemoryRevisionRecord) -> Self {
        Self {
            id: r.id,
            label: r.label,
            state: r.state,
            learned_at: r.learned_at,
            superseded_by: r.superseded_by,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryDetailDto {
    pub item: MemoryCatalogItemDto,
    pub revisions: Vec<MemoryRevisionDto>,
}

impl From<MemoryDetailRecord> for MemoryDetailDto {
    fn from(d: MemoryDetailRecord) -> Self {
        Self {
            item: d.item.into(),
            revisions: d.revisions.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemorySpaceCountDto {
    pub space_id: String,
    pub space_name: String,
    pub sensitivity: String,
    pub active_count: u32,
}

impl From<MemorySpaceCountRecord> for MemorySpaceCountDto {
    fn from(r: MemorySpaceCountRecord) -> Self {
        Self {
            space_id: r.space_id,
            space_name: r.space_name,
            sensitivity: r.sensitivity,
            active_count: r.active_count,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemorySummaryCountsDto {
    pub active: u32,
    pub personal: u32,
    pub needs_verification: u32,
    pub expiring_soon: u32,
    pub archived: u32,
    pub by_space: Vec<MemorySpaceCountDto>,
}

impl From<MemorySummaryCountsRecord> for MemorySummaryCountsDto {
    fn from(r: MemorySummaryCountsRecord) -> Self {
        Self {
            active: r.active,
            personal: r.personal,
            needs_verification: r.needs_verification,
            expiring_soon: r.expiring_soon,
            archived: r.archived,
            by_space: r.by_space.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCreateRequestDto {
    pub text: String,
    pub kind: String,
    /// `personal` or `space`
    pub scope: String,
    /// Required when `scope == "space"`.
    pub space_id: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryCommandRequestDto {
    /// `correct` | `scope` | `dates` | `verify` | `forget` | `restore`
    pub action: String,
    pub memory_id: String,
    pub text: Option<String>,
    /// `conversation` | `personal` | `space`
    pub scope: Option<String>,
    pub space_id: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryMutationResultDto {
    /// The replacement's id after a correction, otherwise the memory's own.
    pub item_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryBulkCommandRequestDto {
    /// `verify` | `forget` | `restore` | `scope`
    pub action: String,
    pub memory_ids: Vec<String>,
    pub scope: Option<String>,
    pub space_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryBulkCommandResultDto {
    pub updated_count: u32,
    /// Memories the action no longer applied to.
    pub skipped_ids: Vec<String>,
    /// Why the action stopped before it reached the rest. What is counted above
    /// was saved.
    pub failure: Option<String>,
}
