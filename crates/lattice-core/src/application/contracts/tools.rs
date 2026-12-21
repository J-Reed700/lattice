//! Tool vocabulary: the tools the registry offers, the calls a model makes and
//! their results, and the input and output records of the built-in tools.

pub mod builtin;
mod calls;
mod date_filters;
mod dto;
pub mod explorer;

pub use calls::{FunctionCall, FunctionResult, RegistryStats, ToolDefinition};
pub use date_filters::normalize_date_filters;
pub use dto::{
    AttachmentItem, CustomQueryToolInput, CustomQueryToolOutput, DocumentEvidence,
    DocumentEvidenceMatch, DocumentListItem, DocumentMetadata, DocumentResult,
    FetchUrlContentInput, FilterMode, FindSourcesInput, FollowLinksInput, FollowLinksOutput,
    FollowedLinkDto, FunctionCallError, GetDocumentInput, GetDocumentOutput, ListAttachmentsOutput,
    ListDocumentsInput, ListDocumentsOutput, SearchMode, SemanticSearchInput, SemanticSearchOutput,
    SortField, SortOrder, WikiSearchInput, WikiSearchOutput, WikiSearchResult, WikiSummaryInput,
    WikiSummaryOutput,
};
