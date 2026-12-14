//! Typed domain facades over [`GitReviewService`].
//!
//! Each facade exposes one cohesive responsibility of the Review subsystem
//! (snapshots, diffs, filters & presets, discussions, repository watching,
//! chat handoff, background AI passes, forge reads, and forge publishing),
//! keeping Tauri commands and other callers coupled only to the slice they
//! orchestrate.

use super::GitReviewService;
use crate::features::git_review::discussions::Writer;
use crate::features::git_review::forge::OpenTarget;
use crate::features::git_review::handoff::HandoffScope;
use lattice_core::application::contracts::git_review::{
    AiPassDto, AnchorDto, ChangeRequestDto, ChangeRequestQueryDto, ChangeRequestSummaryDto,
    CommentDto, DiscussionDto, FileChangeListDto, FileDiffDto, FileSideDto, ForgeHostDto,
    ForgeProjectDto, ForgeUserDto, GitReviewDto, HandoffDto, PresetDto, RefreshOutcomeDto,
    RepositorySettingsDto, SaveReviewLensInputDto, SavedReviewLensDto, SubmitOutcomeDto,
    SyncOutcomeDto, TimelineDto, TimelineItemDto,
};
use lattice_core::domain::git_review::filter::Filter;
use lattice_core::domain::git_review::forge::ReviewVerdict;
use lattice_core::domain::git_review::{
    CommentBody, CommentId, CommentKind, ComparisonSpec, DiffOptions, DiscussionId,
    DiscussionState, ForgeKind, PresetId, PublishState, RepoPath, RevSpec, ReviewId, ReviewLens,
    ReviewLensId, SnapshotId, Suggestion,
};
use lattice_core::shared::Result;
use std::sync::Arc;

impl GitReviewService {
    /// Round creation, comparison switching, and refreshing.
    pub fn snapshots(self: &Arc<Self>) -> SnapshotsFacade<'_> {
        SnapshotsFacade(self)
    }

    /// File lists, diffs, historical file reads, viewed marks, and round interdiffs.
    pub fn diffs(&self) -> DiffsFacade<'_> {
        DiffsFacade(self)
    }

    /// Filter presets and per-repository review settings.
    pub fn filters(&self) -> FiltersFacade<'_> {
        FiltersFacade(self)
    }

    /// Code discussions, comments, and assistant draft lifecycle.
    pub fn threads(&self) -> DiscussionsFacade<'_> {
        DiscussionsFacade(self)
    }

    /// Repository filesystem watching for live staleness updates.
    pub fn watcher(self: &Arc<Self>) -> WatcherFacade<'_> {
        WatcherFacade(self)
    }

    /// Chat binding, comment handoff, Markdown export, and one-turn AI pass prompts.
    pub fn handoff(&self) -> HandoffFacade<'_> {
        HandoffFacade(self)
    }

    /// Background "Review with AI" passes.
    pub fn pass(&self) -> PassFacade<'_> {
        PassFacade(self)
    }

    /// Code hosts, change-request reading/syncing, and remote image fetching.
    pub fn forge(&self) -> ForgeFacade<'_> {
        ForgeFacade(self)
    }

    /// Review lenses attached to reviews and saved reusable lenses.
    pub fn lenses(&self) -> LensesFacade<'_> {
        LensesFacade(self)
    }
}

/// Typed facade for creating reviews and managing snapshot rounds.
#[derive(Clone, Copy)]
pub struct SnapshotsFacade<'a>(&'a Arc<GitReviewService>);

impl SnapshotsFacade<'_> {
    pub async fn create(
        &self,
        root: Option<&str>,
        asked: ComparisonSpec,
        title: Option<String>,
        lens: Option<ReviewLens>,
    ) -> Result<GitReviewDto> {
        self.0.create_with_lens(root, asked, title, lens).await
    }

    pub async fn set_comparison(
        &self,
        id: &ReviewId,
        asked: ComparisonSpec,
    ) -> Result<RefreshOutcomeDto> {
        self.0.set_comparison(id, asked).await
    }

    pub async fn refresh(&self, id: &ReviewId) -> Result<RefreshOutcomeDto> {
        self.0.refresh(id).await
    }
}

/// Typed facade for per-review lenses and saved reusable lenses.
#[derive(Clone, Copy)]
pub struct LensesFacade<'a>(&'a GitReviewService);

impl LensesFacade<'_> {
    pub async fn set_lens(&self, id: &ReviewId, lens: ReviewLens) -> Result<GitReviewDto> {
        self.0.set_lens(id, lens).await
    }

    pub async fn list(&self) -> Result<Vec<SavedReviewLensDto>> {
        self.0.list_lenses().await
    }

    pub async fn save(&self, input: SaveReviewLensInputDto) -> Result<SavedReviewLensDto> {
        self.0.save_lens(input).await
    }

    pub async fn delete(&self, id: &ReviewLensId) -> Result<()> {
        self.0.delete_lens(id).await
    }

    pub async fn read_rubric_file(&self, path: &str) -> Result<String> {
        self.0.read_rubric_file(path).await
    }
}

/// Typed facade for round file listings, file diffs, historical reads, viewed
/// marks, and cross-round interdiffs.
#[derive(Clone, Copy)]
pub struct DiffsFacade<'a>(&'a GitReviewService);

impl DiffsFacade<'_> {
    pub async fn files(
        &self,
        review: &ReviewId,
        snapshot: &SnapshotId,
        filter: &Filter,
    ) -> Result<FileChangeListDto> {
        self.0.files(review, snapshot, filter).await
    }

    pub async fn file_diff(
        &self,
        review: &ReviewId,
        snapshot: &SnapshotId,
        path: &RepoPath,
        options: DiffOptions,
        extended: bool,
    ) -> Result<FileDiffDto> {
        self.0
            .file_diff(review, snapshot, path, options, extended)
            .await
    }

    pub async fn file_at(
        &self,
        review: &ReviewId,
        path: RepoPath,
        commit: RevSpec,
    ) -> Result<FileSideDto> {
        self.0.file_at(review, path, commit).await
    }

    pub async fn set_viewed(&self, review: &ReviewId, path: &RepoPath, viewed: bool) -> Result<()> {
        self.0.set_viewed(review, path, viewed).await
    }

    pub async fn interdiff(
        &self,
        review: &ReviewId,
        path: &RepoPath,
        from_sequence: u32,
        options: DiffOptions,
        extended: bool,
    ) -> Result<FileDiffDto> {
        self.0
            .interdiff(review, path, from_sequence, options, extended)
            .await
    }
}

/// Typed facade for filter presets and per-repository settings.
#[derive(Clone, Copy)]
pub struct FiltersFacade<'a>(&'a GitReviewService);

impl FiltersFacade<'_> {
    pub async fn presets(&self, root: Option<&str>) -> Result<Vec<PresetDto>> {
        self.0.presets(root).await
    }

    pub async fn save_preset(
        &self,
        id: Option<PresetId>,
        root: Option<String>,
        name: &str,
        filter: &Filter,
    ) -> Result<PresetDto> {
        self.0.save_preset(id, root, name, filter).await
    }

    pub async fn delete_preset(&self, id: &PresetId) -> Result<()> {
        self.0.delete_preset(id).await
    }

    pub async fn reorder_presets(&self, root: Option<&str>, order: &[PresetId]) -> Result<()> {
        self.0.reorder_presets(root, order).await
    }

    pub async fn repository_settings(&self, root: &str) -> Result<RepositorySettingsDto> {
        self.0.repository_settings(root).await
    }

    pub async fn set_repository_settings(
        &self,
        dto: RepositorySettingsDto,
    ) -> Result<RepositorySettingsDto> {
        self.0.set_repository_settings(dto).await
    }
}

/// Typed facade for review discussions, comments, and assistant drafts.
#[derive(Clone, Copy)]
pub struct DiscussionsFacade<'a>(&'a GitReviewService);

impl DiscussionsFacade<'_> {
    pub async fn list(
        &self,
        review: &ReviewId,
        path: Option<&RepoPath>,
    ) -> Result<Vec<DiscussionDto>> {
        self.0.discussions(review, path).await
    }

    pub async fn add_discussion(
        &self,
        review: &ReviewId,
        anchor: AnchorDto,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        writer: Writer,
    ) -> Result<DiscussionDto> {
        self.0
            .add_discussion(review, anchor, kind, body, suggestion, writer)
            .await
    }

    pub async fn add_comment(
        &self,
        discussion: &DiscussionId,
        kind: CommentKind,
        body: CommentBody,
        suggestion: Option<Suggestion>,
        writer: Writer,
    ) -> Result<DiscussionDto> {
        self.0
            .add_comment(discussion, kind, body, suggestion, writer)
            .await
    }

    pub async fn edit_comment(
        &self,
        comment: &CommentId,
        kind: Option<CommentKind>,
        body: Option<CommentBody>,
        suggestion: Option<Option<Suggestion>>,
    ) -> Result<DiscussionDto> {
        self.0.edit_comment(comment, kind, body, suggestion).await
    }

    pub async fn delete_comment(&self, comment: &CommentId) -> Result<()> {
        self.0.delete_comment(comment).await
    }

    pub async fn set_state(
        &self,
        discussion: &DiscussionId,
        state: DiscussionState,
    ) -> Result<DiscussionDto> {
        self.0.set_discussion_state(discussion, state).await
    }

    pub async fn accept_drafts(&self, comments: &[CommentId]) -> Result<()> {
        self.0.accept_drafts(comments).await
    }

    pub async fn dismiss_drafts(&self, comments: &[CommentId]) -> Result<()> {
        self.0.dismiss_drafts(comments).await
    }
}

/// Typed facade for live repository watching.
#[derive(Clone, Copy)]
pub struct WatcherFacade<'a>(&'a Arc<GitReviewService>);

impl WatcherFacade<'_> {
    pub async fn watch(&self, review: &ReviewId) -> Result<()> {
        self.0.watch(review).await
    }

    pub fn unwatch(&self, review: &ReviewId) {
        self.0.unwatch(review);
    }
}

/// Typed facade for chat binding, handoff composition, and Markdown export.
#[derive(Clone, Copy)]
pub struct HandoffFacade<'a>(&'a GitReviewService);

impl HandoffFacade<'_> {
    pub async fn bind_conversation(&self, conversation_id: &str, review: &ReviewId) -> Result<()> {
        self.0.bind_conversation(conversation_id, review).await
    }

    pub async fn compose_handoff(
        &self,
        review: &ReviewId,
        scope: &HandoffScope,
    ) -> Result<HandoffDto> {
        self.0.compose_handoff(review, scope).await
    }

    pub async fn mark_sent(&self, comments: &[CommentId]) -> Result<()> {
        self.0.mark_sent(comments).await
    }

    pub async fn compose_ai_pass(&self, review: &ReviewId, filter: &Filter) -> Result<String> {
        self.0.compose_ai_pass(review, filter).await
    }

    pub async fn export_markdown(&self, review: &ReviewId, scope: &HandoffScope) -> Result<String> {
        self.0.export_markdown(review, scope).await
    }
}

/// Typed facade for background "Review with AI" passes.
#[derive(Clone, Copy)]
pub struct PassFacade<'a>(&'a GitReviewService);

impl PassFacade<'_> {
    pub async fn start(
        &self,
        review: &ReviewId,
        filter: &Filter,
        conversation: &str,
        verify: bool,
    ) -> Result<AiPassDto> {
        self.0
            .start_ai_pass(review, filter, conversation, verify)
            .await
    }

    pub async fn cancel(&self, job: &str) -> Result<()> {
        self.0.cancel_ai_pass(job).await
    }
}

/// Typed facade for code hosts, change-request reading/syncing, and publishing.
#[derive(Clone, Copy)]
pub struct ForgeFacade<'a>(&'a GitReviewService);

impl<'a> ForgeFacade<'a> {
    /// Publishing comments, verdicts, thread resolution, and timeline notes to
    /// the code host.
    pub fn publish(&self) -> ForgePublishFacade<'a> {
        ForgePublishFacade(self.0)
    }

    pub async fn hosts(&self) -> Result<Vec<ForgeHostDto>> {
        self.0.forge_hosts().await
    }

    pub async fn save_host(
        &self,
        host: &str,
        kind: ForgeKind,
        api_base: Option<String>,
        aliases: Vec<String>,
        token: Option<String>,
        read_only: Option<bool>,
    ) -> Result<ForgeHostDto> {
        self.0
            .save_forge_host(host, kind, api_base, aliases, token, read_only)
            .await
    }

    pub async fn remove_host(&self, host: &str) -> Result<()> {
        self.0.remove_forge_host(host).await
    }

    pub async fn test_host(&self, host: &str) -> Result<ForgeUserDto> {
        self.0.test_forge_host(host).await
    }

    pub async fn projects(&self, root: &str) -> Result<Vec<ForgeProjectDto>> {
        self.0.forge_projects(root).await
    }

    pub async fn list_change_requests(
        &self,
        project: &ForgeProjectDto,
        query: ChangeRequestQueryDto,
    ) -> Result<Vec<ChangeRequestSummaryDto>> {
        self.0.list_change_requests(project, query).await
    }

    pub async fn open_change_request(
        &self,
        target: OpenTarget,
        root: Option<&str>,
    ) -> Result<GitReviewDto> {
        self.0.open_change_request(target, root).await
    }

    pub async fn change_request(&self, id: &ReviewId) -> Result<ChangeRequestDto> {
        self.0.change_request(id).await
    }

    pub async fn timeline(&self, id: &ReviewId) -> Result<TimelineDto> {
        self.0.timeline(id).await
    }

    pub async fn sync(&self, id: &ReviewId) -> Result<SyncOutcomeDto> {
        self.0.sync_forge(id).await
    }

    pub async fn load_remote_image(&self, id: &ReviewId, url: &str) -> Result<String> {
        self.0.load_remote_image(id, url).await
    }
}

/// Typed facade for explicit user-initiated writes to a code host.
#[derive(Clone, Copy)]
pub struct ForgePublishFacade<'a>(&'a GitReviewService);

impl ForgePublishFacade<'_> {
    pub async fn set_publish_mode(&self, comments: &[CommentId], mode: PublishState) -> Result<()> {
        self.0.set_publish_mode(comments, mode).await
    }

    pub async fn comment_now(&self, id: &CommentId, as_file: bool) -> Result<CommentDto> {
        self.0.comment_now(id, as_file).await
    }

    pub async fn submit_review(
        &self,
        id: &ReviewId,
        body: &str,
        verdict: ReviewVerdict,
        as_file: &[CommentId],
    ) -> Result<SubmitOutcomeDto> {
        self.0.submit_forge_review(id, body, verdict, as_file).await
    }

    pub async fn set_resolved(
        &self,
        discussion: &DiscussionId,
        resolved: bool,
    ) -> Result<DiscussionDto> {
        self.0.set_forge_resolved(discussion, resolved).await
    }

    pub async fn post_timeline_comment(
        &self,
        id: &ReviewId,
        body: &str,
    ) -> Result<TimelineItemDto> {
        self.0.post_timeline_comment(id, body).await
    }
}
