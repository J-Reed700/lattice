//! What crosses IPC for Review (docs/design/2026-12-11-review.md §9.1,
//! §11.10): specta DTOs, camelCase on the wire, with their mappings from the
//! domain (`domain::git_review`) and the git port.
//!
//! A DTO is a wire shape and nothing more. Rules live in the domain: turning
//! a DTO into a domain value goes through the domain's own constructors
//! (`RepoPath::parse`, `RevSpec::parse`, `GlobPattern::parse`, …), so a value
//! that reaches the feature has already passed its invariants, and a refusal
//! carries the domain's message to the user as `AppError::InvalidInput`.
//!
//! One file per topic: the repository and its refs, the comparison, a review
//! and its rounds, the list of changed files, a file's diff, filters,
//! discussions and the events that tell the page a review moved.

mod comparison;
mod diff;
mod discussion;
mod error;
mod events;
mod files;
mod filter;
mod focus;
mod forge;
mod forge_publish;
mod handoff;
mod lens;
mod pass;
mod repository;
mod review;

pub use comparison::{ComparisonSpecDto, DocumentSourceDto};
pub use diff::{
    DiffOptionsDto, EolDto, FileDiffDto, FileSideDto, InlineEditDto, LineChangeDto, LineEndingDto,
    LineSpanDto, TextDiffDto, WhitespaceDto,
};
pub use discussion::{
    AnchorDto, AnchorPlace, AnchorStatusDto, AuthorDto, CommentDto, CommentKindDto,
    CommentStatusDto, DiscussionDto, DiscussionStateDto, SideDto, SuggestionEditDto,
};
pub use events::{ReviewChangedDto, REVIEW_CHANGED_EVENT};
pub use files::{ChangeKindDto, FileChangeDto, FileChangeListDto, HiddenCountDto, ViewedDto};
pub use filter::{FilterDto, PresetDto, RepositorySettingsDto};
pub use focus::GitReviewFocusDto;
pub use forge::{
    ChangeRequestDto, ChangeRequestQueryDto, ChangeRequestRefDto, ChangeRequestStateDto,
    ChangeRequestSummaryDto, ChecksDto, ChecksStateDto, ForgeCapabilitiesDto, ForgeHostDto,
    ForgeKindDto, ForgeProjectDto, ForgeUserDto, OriginDto, ReviewSourceDto, ReviewerDto,
    ReviewerVerdictDto, SyncOutcomeDto, TimelineDto, TimelineItemDto,
};
pub use forge_publish::{
    FailedCommentDto, PublishModeDto, PublishStateDto, ReviewVerdictDto, SubmitOutcomeDto,
};
pub use handoff::{HandoffDto, HandoffScopeDto};
pub use lens::{
    ReviewLensDto, ReviewLensKindDto, ReviewSourceKindDto, SaveReviewLensInputDto,
    SavedReviewLensDto,
};
pub use pass::{AiPassDto, AiPassModeDto};
pub use repository::{
    CommitSummaryDto, GitRepositoryDto, HeadStateDto, ObjectFormatDto, RefKindDto, RefSummaryDto,
};
pub use review::{
    GitReviewDto, GitReviewSummaryDto, HeadKindDto, RefreshOutcomeDto, ReviewStateDto, SnapshotDto,
    StalenessDto,
};
