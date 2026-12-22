//! What a turn may search: its space scope, confined to the documents the chat
//! is pinned to, and the reasons to search nothing.

use std::time::Instant;

use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::features::conversation::chat::ports::ChatRuntime;
use crate::features::conversation::chat::scope::ScopeSnapshot;
use crate::features::conversation::chat::ChatTurn;

use super::super::{
    elapsed_ms, load_space_document_scope, RetrievalSubTimingMetrics, SpaceDocumentScope,
    DEFAULT_SPACE_ID,
};
use super::NothingToSearch;

/// The scope to search, or why this turn searches nothing.
pub(super) async fn searchable_scope(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    snapshot: Option<&ScopeSnapshot>,
    cancel: &CancellationToken,
    timings: &mut RetrievalSubTimingMetrics,
) -> Result<SpaceDocumentScope, NothingToSearch> {
    let (scope, scope_load_ms) = load_scope(container, turn, snapshot).await;
    timings.kb_scope_load_ms = scope_load_ms;
    let Some(scope) = scope else {
        warn!(
            conversation_id = turn.conversation_id,
            "Unable to resolve hard space scope; failing closed before retrieval"
        );
        return Err(NothingToSearch {
            reason: Some("the conversation scope could not be resolved".to_string()),
            scope_is_linked: false,
        });
    };
    if let Some(reason) = reason_to_search_nothing(turn, &scope) {
        return Err(NothingToSearch {
            reason: Some(reason),
            scope_is_linked: is_linked(&scope),
        });
    }
    if cancel.is_cancelled() {
        return Err(stopped(&scope));
    }
    Ok(scope)
}

/// The turn's space scope, from its snapshot when that resolved, and how long
/// loading it took.
async fn load_scope(
    container: &dyn ChatRuntime,
    turn: ChatTurn<'_>,
    snapshot: Option<&ScopeSnapshot>,
) -> (Option<SpaceDocumentScope>, u64) {
    if let Some(snapshot) = snapshot.filter(|s| s.resolved) {
        return (snapshot.space.clone(), snapshot.load_ms);
    }
    let scope_load_start = Instant::now();
    let mut loaded = load_space_document_scope(container, turn.conversation_id).await;
    if let Some(scope) = loaded.as_mut() {
        // A chat pinned to particular documents searches those and no others. The
        // focus was already intersected with this same space scope, so this can
        // only ever remove ids; when it removes all of them the request named
        // nothing this chat can reach, and the turn searches nothing rather than
        // falling back to the whole space.
        turn.focus.confine(&mut scope.document_ids);
    }
    (loaded, elapsed_ms(scope_load_start))
}

/// Why a resolved scope still leaves nothing to search, when it does.
fn reason_to_search_nothing(turn: ChatTurn<'_>, scope: &SpaceDocumentScope) -> Option<String> {
    if turn.focus.blocks_everything() {
        warn!(
            conversation_id = turn.conversation_id,
            space_id = scope.space_id.as_str(),
            "Focus documents are outside this conversation's space; searching nothing"
        );
        return Some(turn.focus.unavailable_reason().to_string());
    }

    if scope.document_ids.is_empty() {
        info!(
            conversation_id = turn.conversation_id,
            space_id = scope.space_id.as_str(),
            "Space scope contains no indexed documents; skipping KB retrieval"
        );
        return Some(if scope.space_id == DEFAULT_SPACE_ID {
            "the vault has no indexed documents yet".to_string()
        } else {
            "no indexed documents are assigned to this conversation’s space".to_string()
        });
    }
    None
}

/// Whether the scope is a linked-document space rather than the vault.
pub(super) fn is_linked(scope: &SpaceDocumentScope) -> bool {
    scope.space_id != DEFAULT_SPACE_ID
}

/// A turn stopped after its scope resolved: nothing searched, no reason.
pub(super) fn stopped(scope: &SpaceDocumentScope) -> NothingToSearch {
    NothingToSearch {
        reason: None,
        scope_is_linked: is_linked(scope),
    }
}
