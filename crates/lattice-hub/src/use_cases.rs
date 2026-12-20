//! Single-responsibility hub use cases.
//!
//! Each use case accepts only a [`Permit<A>`] minted by [`crate::Policy`],
//! making unauthorized invocation unrepresentable at compile time.

use std::sync::Arc;

use crate::domain::{
    Cursor, HubError, HubResult, ListPage, MemoryFact, Passage, PassageQuery, QueryValidationError,
    RecallQuery, SearchPage, SourceRef, SourceText,
};
use crate::policy::{Permit, Read, Recall, Search};
use crate::ports::{MemoryRecall, PassageSearch, SourceReader};

/// Executes scoped hybrid passage search.
pub struct SearchKnowledge {
    search: Arc<dyn PassageSearch>,
}

impl SearchKnowledge {
    /// Wires the search use case to a [`PassageSearch`] port.
    pub fn new(search: Arc<dyn PassageSearch>) -> Self {
        Self { search }
    }

    /// Validates query bounds and delegates to the search port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Search>,
        q: &PassageQuery,
    ) -> HubResult<SearchPage<Passage>> {
        q.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.search.search(q, permit.scope()).await
    }
}

/// Reads full source text by passage or document identifier.
pub struct ReadSource {
    reader: Arc<dyn SourceReader>,
}

impl ReadSource {
    /// Wires the read use case to a [`SourceReader`] port.
    pub fn new(reader: Arc<dyn SourceReader>) -> Self {
        Self { reader }
    }

    /// Validates the source reference and delegates to the reader port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Read>,
        at: &SourceRef,
        cursor: Option<&Cursor>,
    ) -> HubResult<ListPage<SourceText>> {
        if let SourceRef::Document { id } = at {
            if id.trim().is_empty() {
                return Err(HubError::InvalidQuery(
                    QueryValidationError::EmptyDocumentId.to_string(),
                ));
            }
        }
        self.reader.read(at, cursor, permit.scope()).await
    }
}

/// Recalls remembered facts with deterministic keyset pagination.
pub struct RecallMemory {
    recall: Arc<dyn MemoryRecall>,
}

impl RecallMemory {
    /// Wires the recall use case to a [`MemoryRecall`] port.
    pub fn new(recall: Arc<dyn MemoryRecall>) -> Self {
        Self { recall }
    }

    /// Validates query bounds and delegates to the recall port under `permit`.
    pub async fn run(
        &self,
        permit: Permit<Recall>,
        q: &RecallQuery,
    ) -> HubResult<ListPage<MemoryFact>> {
        q.validate()
            .map_err(|err| HubError::InvalidQuery(err.to_string()))?;
        self.recall.recall(q, permit.scope()).await
    }
}
