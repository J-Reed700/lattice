/** Barrel re-exporting domain-focused git-review query and mutation modules. */
export { gitReviewKeys } from './keys';

export {
  fileDiffQueryOptions,
  prefetchFileDiff,
  useFileDiff,
  usePrefetchFileDiff,
  useReviewFiles,
  useSetViewed,
  useStatsRefresh,
  type FileDiffArgs,
  type SetViewedArgs,
} from './diffQueries';

export {
  useDeleteReviewLens,
  useLibraryDocuments,
  useReviewLenses,
  useSaveReviewLens,
  useSetReviewLens,
} from './lenses';

export {
  useDeletePreset,
  usePresets,
  useRememberPreset,
  useReorderPresets,
  useRepositorySettings,
  useSavePreset,
  useSetRepositorySettings,
  type RememberPresetArgs,
  type SavePresetArgs,
} from './presetQueries';

export {
  COMMIT_LIMIT,
  repositoryQueryOptions,
  useCommits,
  useCreateReview,
  useDeleteReview,
  useRefreshReview,
  useRefs,
  useRenameReview,
  useRepositories,
  useRepository,
  useReview,
  useReviews,
  useSetComparison,
  useSetReviewState,
  type CreateReviewArgs,
} from './reviewQueries';
