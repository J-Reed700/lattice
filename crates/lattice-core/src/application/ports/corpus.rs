//! Segregated ports for unified corpus source providers (ISP).
//!
//! Each provider adapter (e.g. `library`, `explorer`) implements these narrow
//! traits in its own feature slice, and `features::corpus` composes them solely
//! through these traits.

use crate::application::contracts::corpus::{
    CorpusEntryContentDto, CorpusEntryPageDto, CorpusListRequestDto, CorpusSearchPageDto,
    CorpusSearchRequestDto, CorpusSourceDto,
};
use crate::domain::corpus::CorpusSourceId;
use crate::shared::Result;
use async_trait::async_trait;

/// Lists the corpus sources owned by a provider.
#[async_trait]
pub trait CorpusCatalogPort: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn list_sources(&self) -> Result<Vec<CorpusSourceDto>>;
}

/// Browses and reads entries inside a provider's corpus sources.
#[async_trait]
pub trait CorpusBrowserPort: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn list_entries(&self, req: &CorpusListRequestDto) -> Result<CorpusEntryPageDto>;
    async fn read_entry(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<CorpusEntryContentDto>;
    async fn read_entry_bytes(
        &self,
        source_id: &CorpusSourceId,
        entry_path: &str,
    ) -> Result<Vec<u8>>;
}

/// Searches entries and passages within a single corpus source.
#[async_trait]
pub trait CorpusSearchPort: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto>;
}

/// Performs host actions (such as revealing an entry in the OS file manager).
#[async_trait]
pub trait CorpusActionPort: Send + Sync {
    fn provider_id(&self) -> &'static str;
    async fn reveal_entry(&self, source_id: &CorpusSourceId, entry_path: &str) -> Result<()>;
}
