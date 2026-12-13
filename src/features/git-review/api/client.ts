import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

import { gitReviewChatApi } from './chatClient';
import { gitReviewDiscussionsApi } from './discussionsClient';
import { gitReviewForgeApi } from './forgeClient';
import { gitReviewForgePublishApi } from './forgePublishClient';
import { gitReviewLensesApi } from './lensesClient';
import { gitReviewPassApi } from './passClient';

import type { DomainComparisonSpecDto, ReviewLensDto } from './reviewTypes';

/**
 * The `git_review` commands (design §9.2). Review reads a repository and
 * never writes to it; everything here asks the backend, which owns the
 * comparison, the diffs and the filters.
 */
export const gitReviewApi = {
  /** The repository containing `path`, the worktree root or any folder in it; a folder in none is an error. */
  gitReviewOpenRepository: (path: string): Promise<ApiResult<Wire.GitRepositoryDto>> =>
    apiCall('git_review_open_repository', { path }),

  /** Branches, remote branches and tags, narrowed to those matching `query`. */
  gitReviewListRefs: (
    root: string,
    query?: string | null,
    limit?: number | null,
  ): Promise<ApiResult<Wire.RefSummaryDto[]>> =>
    apiCall('git_review_list_refs', { root, query: query ?? null, limit: limit ?? null }),

  /** Commits reachable from `head` and not from `exclude`, newest first, optionally only those touching `path`. */
  gitReviewListCommits: (
    root: string,
    head: string,
    options: { exclude?: string | null; path?: string | null; limit?: number | null } = {},
  ): Promise<ApiResult<Wire.CommitSummaryDto[]>> =>
    apiCall('git_review_list_commits', {
      root,
      head,
      exclude: options.exclude ?? null,
      path: options.path ?? null,
      limit: options.limit ?? null,
    }),

  gitReviewCreate: (
    root: string | null,
    comparison: DomainComparisonSpecDto,
    title?: string | null,
    lens?: ReviewLensDto | null,
  ): Promise<ApiResult<Wire.GitReviewDto>> =>
    apiCall('git_review_create', {
      root,
      comparison: comparison as Wire.ComparisonSpecDto,
      title: title ?? null,
      ...(lens !== undefined ? { lens } : {}),
    }),

  /** The saved reviews of one repository, or of every repository, most recently updated first. */
  gitReviewList: (root?: string | null): Promise<ApiResult<Wire.GitReviewSummaryDto[]>> =>
    apiCall('git_review_list', { root: root ?? null }),

  gitReviewGet: (reviewId: string): Promise<ApiResult<Wire.GitReviewDto>> => apiCall('git_review_get', { reviewId }),

  /** Resolves a new comparison into a new snapshot. */
  gitReviewSetComparison: (
    reviewId: string,
    comparison: Wire.ComparisonSpecDto,
  ): Promise<ApiResult<Wire.RefreshOutcomeDto>> => apiCall('git_review_set_comparison', { reviewId, comparison }),

  /** Resolves the comparison again into a new snapshot. */
  gitReviewRefresh: (reviewId: string): Promise<ApiResult<Wire.RefreshOutcomeDto>> =>
    apiCall('git_review_refresh', { reviewId }),

  gitReviewRename: (reviewId: string, title: string): Promise<ApiResult<null>> =>
    apiCall('git_review_rename', { reviewId, title }),

  gitReviewSetState: (reviewId: string, state: Wire.GitReviewSummaryDto['state']): Promise<ApiResult<null>> =>
    apiCall('git_review_set_state', { reviewId, state }),

  /** Deletes a review; with `withConversations`, the chats bound to it go too. */
  gitReviewDelete: (reviewId: string, withConversations: boolean): Promise<ApiResult<null>> =>
    apiCall('git_review_delete', { reviewId, withConversations }),

  /** The snapshot's files through `filter`, with what the filter hid and why. */
  gitReviewFiles: (
    reviewId: string,
    snapshotId: string,
    filter: Wire.FilterDto,
  ): Promise<ApiResult<Wire.FileChangeListDto>> => apiCall('git_review_files', { reviewId, snapshotId, filter }),

  /** One file's two sides and the diff between them; `extended` reads past the usual size limit once. */
  gitReviewFileDiff: (
    reviewId: string,
    snapshotId: string,
    path: string,
    options: Wire.DiffOptionsDto,
    extended: boolean,
  ): Promise<ApiResult<Wire.FileDiffDto>> =>
    apiCall('git_review_file_diff', { reviewId, snapshotId, path, options, extended }),

  /** A file as it was at another commit, for a reference that points outside the snapshot. */
  gitReviewFileAt: (reviewId: string, path: string, commit: string): Promise<ApiResult<Wire.FileSideDto>> =>
    apiCall('git_review_file_at', { reviewId, path, commit }),

  /** Marks the file viewed at its current version, or clears the mark. */
  gitReviewSetViewed: (reviewId: string, path: string, viewed: boolean): Promise<ApiResult<null>> =>
    apiCall('git_review_set_viewed', { reviewId, path, viewed }),

  /** The presets that apply to a repository: its own, then those for every repository. */
  gitReviewPresets: (root: string | null): Promise<ApiResult<Wire.PresetDto[]>> =>
    apiCall('git_review_presets', { root }),

  /** Saves a preset; without an `id` it is a new one. A `root` keeps it to that repository. */
  gitReviewSavePreset: (preset: {
    id: string | null;
    root: string | null;
    name: string;
    filter: Wire.FilterDto;
  }): Promise<ApiResult<Wire.PresetDto>> => apiCall('git_review_save_preset', preset),

  gitReviewDeletePreset: (id: string): Promise<ApiResult<null>> => apiCall('git_review_delete_preset', { id }),

  /** Puts the presets the repository lists in the order of `ids`, which must name each of them once. */
  gitReviewReorderPresets: (root: string | null, ids: string[]): Promise<ApiResult<null>> =>
    apiCall('git_review_reorder_presets', { root, ids }),

  gitReviewRepositorySettings: (root: string): Promise<ApiResult<Wire.RepositorySettingsDto>> =>
    apiCall('git_review_repository_settings', { root }),

  /** Saves a repository's settings, `lastPresetId` included, and answers with them as kept. */
  gitReviewSetRepositorySettings: (
    settings: Wire.RepositorySettingsDto,
  ): Promise<ApiResult<Wire.RepositorySettingsDto>> =>
    apiCall('git_review_set_repository_settings', { settings }),

  ...gitReviewDiscussionsApi,
  ...gitReviewChatApi,
  ...gitReviewPassApi,
  ...gitReviewForgeApi,
  ...gitReviewForgePublishApi,
  ...gitReviewLensesApi,
};
