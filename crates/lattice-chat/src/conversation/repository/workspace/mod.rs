//! Conversation workspace persistence. All SQL and transaction ownership stays here.
use super::ConversationRepository;
use crate::conversation::dto::{
    CompactionRecordDto, ConversationDto, ListConversationsResponseDto,
    RenameConversationResponseDto,
};
use crate::conversation::message_bookmark_dto::*;
use crate::conversation::space_dto::*;
use crate::conversation::workspace_dto::*;
use chrono::Utc;
use lattice_core::shared::error::AppError;
use sqlx::{QueryBuilder, Sqlite};
use std::collections::HashSet;
const DEFAULT_SPACE_ID: &str = "space_general";

mod bookmarks;
mod explorer;
mod journals;
mod listing;
mod memberships;
mod retrieval;
mod sources;
mod spaces;
mod state;

use lattice_core::shared::persistence::Page;
use listing::{build_fts_query, listing_response, ConversationListRow, ConversationListing};
use spaces::ensure_standard_space;

#[cfg(test)]
mod tests;
