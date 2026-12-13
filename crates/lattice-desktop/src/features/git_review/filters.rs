//! What the columns show: a round's file list through a filter, the presets
//! that save filters, and a repository's review settings (design §7.3, §9).
//!
//! The filter is the domain's one rule, `filter::apply`, so the file rail, the
//! columns and the model's `review_files` tool agree on what "shown" means.
//! This gathers its inputs (the round's files, the person's "viewed" marks,
//! the discussions per file), compiles the globs, and reports what was
//! hidden and why: shown plus hidden is the round's total, always.

use super::errors::snapshot_not_found;
use super::globs::GlobSet;
use super::repository::{self, DiscussionCount, Preset, RepositorySettings, SnapshotListing};
use super::service::{blocking, folder_key, fresh_id, GitReviewService};
use lattice_core::application::contracts::git_review::{
    FileChangeDto, FileChangeListDto, FilterDto, HiddenCountDto, PresetDto, RepositorySettingsDto,
};
use lattice_core::domain::git_review::filter::{self, FileFacts, Filter, GlobPattern};
use lattice_core::domain::git_review::viewed::{is_viewed, Mark};
use lattice_core::domain::git_review::{
    FileChange, PresetId, RepoPath, RevSpec, ReviewId, SnapshotId,
};
use lattice_core::shared::fs::CanonicalRoot;
use lattice_core::shared::{AppError, Result};
use std::collections::HashMap;

/// The longest preset name, in characters.
const MAX_PRESET_NAME_CHARS: usize = 80;

impl GitReviewService {
    /// A round's files through `filter`, with what it hid.
    pub async fn files(
        &self,
        review: &ReviewId,
        snapshot: &SnapshotId,
        filter: &Filter,
    ) -> Result<FileChangeListDto> {
        let listing = repository::snapshot_listing(&self.database, review, snapshot)
            .await?
            .ok_or_else(snapshot_not_found)?;
        list_files(&listing, filter)
    }

    /// The presets a repository's filter bar lists: its own and the shared
    /// ones. With no `root`, the shared ones alone.
    pub async fn presets(&self, root: Option<&str>) -> Result<Vec<PresetDto>> {
        let root = self.optional_root_of(root).await;
        Ok(
            repository::list_presets(&self.database, root.as_ref().map(CanonicalRoot::as_str))
                .await?
                .iter()
                .map(preset_dto)
                .collect(),
        )
    }

    /// Saves a filter under a name: a new preset at the end of the list, or,
    /// with an `id`, a change to that preset that keeps its place. A filter
    /// whose patterns can't be applied is refused.
    pub async fn save_preset(
        &self,
        id: Option<PresetId>,
        root: Option<String>,
        name: &str,
        filter: &Filter,
    ) -> Result<PresetDto> {
        let name = validated_preset_name(name)?;
        // A preset that can't be applied would break the repository's filter bar
        // every time it opens with this one as its last: refuse it now.
        filter.validate()?;
        GlobSet::compile(&filter.include)?;
        GlobSet::compile(&filter.exclude)?;
        let id = match id {
            Some(id) => id,
            None => fresh_id(PresetId::parse)?,
        };
        let root = root.filter(|root| !root.trim().is_empty());
        let root = self.optional_root_of(root.as_deref()).await;
        let saved = repository::save_preset(
            &self.database,
            &id,
            root.as_ref().map(CanonicalRoot::as_str),
            &name,
            filter,
            self.now(),
        )
        .await?;
        Ok(preset_dto(&saved))
    }

    pub async fn delete_preset(&self, id: &PresetId) -> Result<()> {
        repository::delete_preset(&self.database, id).await
    }

    /// Puts the repository's presets in `order`, which must name each of them
    /// once.
    pub async fn reorder_presets(&self, root: Option<&str>, order: &[PresetId]) -> Result<()> {
        let root = self.optional_root_of(root).await;
        repository::reorder_presets(
            &self.database,
            root.as_ref().map(CanonicalRoot::as_str),
            order,
        )
        .await
    }

    /// What Review keeps for the repository at `root`.
    pub async fn repository_settings(&self, root: &str) -> Result<RepositorySettingsDto> {
        let session = self.session(root).await?;
        let settings = self.settings(&folder_key(&session)?).await?;
        Ok(settings_dto(&settings))
    }

    /// Saves what Review keeps for a repository. The base must be something
    /// the repository can resolve, the globs must be valid patterns, and the
    /// last preset one the repository lists.
    pub async fn set_repository_settings(
        &self,
        dto: RepositorySettingsDto,
    ) -> Result<RepositorySettingsDto> {
        let session = self.session(&dto.root).await?;
        let settings = RepositorySettings {
            root: folder_key(&session)?.into_string(),
            default_base: dto
                .default_base
                .filter(|base| !base.trim().is_empty())
                .map(|base| RevSpec::parse(&base))
                .transpose()?,
            generated_globs: dto
                .generated_globs
                .iter()
                .map(|glob| GlobPattern::parse(glob))
                .collect::<std::result::Result<_, _>>()?,
            last_preset: dto
                .last_preset_id
                .map(|id| PresetId::parse(&id))
                .transpose()?,
        };
        GlobSet::compile(&settings.generated_globs)?;
        if let Some(base) = settings.default_base.clone() {
            let session = std::sync::Arc::clone(&session);
            blocking(move || {
                session.git()?.resolve(&base).map(|_| ()).map_err(|_| {
                    AppError::InvalidInput(format!(
                        "\"{base}\" isn't a branch or revision in this repository."
                    ))
                })
            })
            .await?;
        }
        repository::save_settings(&self.database, &settings, self.now()).await?;
        Ok(settings_dto(&settings))
    }
}

/// The files of `listing` that `filter` shows, and what it hid.
fn list_files(listing: &SnapshotListing, filter: &Filter) -> Result<FileChangeListDto> {
    let include = GlobSet::compile(&filter.include)?;
    let exclude = GlobSet::compile(&filter.exclude)?;
    let marks: HashMap<&RepoPath, &Mark> = listing
        .marks
        .iter()
        .map(|mark| (&mark.path, mark))
        .collect();
    let facts = |file: &FileChange| {
        let counts = discussions_in(&listing.discussions, file);
        FileFacts {
            viewed: is_viewed(marks.get(&file.path).copied(), file),
            discussions: counts.total,
            unresolved: counts.open,
        }
    };
    let filtered = filter::apply(filter, &include, &exclude, &listing.files, facts);
    let files = filtered
        .shown
        .iter()
        .map(|file| {
            let FileFacts {
                viewed, unresolved, ..
            } = facts(file);
            FileChangeDto::new(file, viewed, unresolved)
        })
        .collect();
    Ok(FileChangeListDto {
        snapshot_id: listing.context.snapshot.id.as_str().to_owned(),
        files,
        total: u32::try_from(listing.files.len()).unwrap_or(u32::MAX),
        hidden_by: filtered
            .hidden_by
            .iter()
            .map(|(reason, count)| HiddenCountDto {
                reason: reason.as_str().to_owned(),
                count: *count,
            })
            .collect(),
        truncated: listing.context.snapshot.truncated,
    })
}

/// The discussions in a file: those anchored to its path, and, for a renamed
/// file, to the path it had. A copy's source is a file of its own, which keeps
/// its discussions.
fn discussions_in(counts: &HashMap<String, DiscussionCount>, file: &FileChange) -> DiscussionCount {
    let own = counts.get(file.path.as_str()).copied().unwrap_or_default();
    match file.renamed_from().and_then(|old| counts.get(old.as_str())) {
        Some(old) => DiscussionCount {
            total: own.total.saturating_add(old.total),
            open: own.open.saturating_add(old.open),
        },
        None => own,
    }
}

fn validated_preset_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::InvalidInput("A preset needs a name.".to_owned()));
    }
    if name.chars().count() > MAX_PRESET_NAME_CHARS {
        return Err(AppError::InvalidInput(format!(
            "A preset's name is limited to {MAX_PRESET_NAME_CHARS} characters."
        )));
    }
    Ok(name.to_owned())
}

fn preset_dto(preset: &Preset) -> PresetDto {
    PresetDto {
        id: preset.id.as_str().to_owned(),
        root: preset.root.clone(),
        name: preset.name.clone(),
        filter: FilterDto::from(&preset.filter),
        position: preset.position,
    }
}

fn settings_dto(settings: &RepositorySettings) -> RepositorySettingsDto {
    RepositorySettingsDto {
        root: settings.root.clone(),
        default_base: settings
            .default_base
            .as_ref()
            .map(|base| base.as_str().to_owned()),
        generated_globs: settings
            .generated_globs
            .iter()
            .map(|glob| glob.as_str().to_owned())
            .collect(),
        last_preset_id: settings
            .last_preset
            .as_ref()
            .map(|preset| preset.as_str().to_owned()),
    }
}
