//! Corpus feature dependency injection registrar on `Container`.

use super::service::CompositeCorpusService;
use crate::interfaces::di::Container;
use std::sync::Arc;

impl Container {
    /// Unified corpus source service aggregating registered providers.
    pub fn corpus(&self) -> &Arc<CompositeCorpusService> {
        &self.services().corpus
    }
}
