import type * as Wire from '@/lib/bindings';

import type { ChangeRequestQuery } from './forgeClient';

/**
 * Every cached read of Review has its key here, apart from the modules that
 * read and write them, so `invalidation.ts` can name the entries a change
 * makes stale without importing a module that imports it back.
 */

const ALL = ['git-review'] as const;

/**
 * Every cached read of Review, by what it reads. The prefixes (`reviewLists`,
 * `filesOf`, …) exist so a write can name all the entries it makes stale.
 */
export const gitReviewKeys = {
  all: ALL,
  repositories: [...ALL, 'repository'] as const,
  repository: (path: string) => [...ALL, 'repository', path] as const,
  refsAll: [...ALL, 'refs'] as const,
  refs: (root: string, query: string) => [...ALL, 'refs', root, query] as const,
  commitsAll: [...ALL, 'commits'] as const,
  commits: (root: string, head: string, limit = 200) => [...ALL, 'commits', root, head, limit] as const,
  reviewLists: [...ALL, 'reviews'] as const,
  reviews: (root: string | null) => [...ALL, 'reviews', root] as const,
  review: (reviewId: string) => [...ALL, 'review', reviewId] as const,
  filesAll: [...ALL, 'files'] as const,
  filesOf: (reviewId: string) => [...ALL, 'files', reviewId] as const,
  filesOfSnapshot: (reviewId: string, snapshotId: string) => [...ALL, 'files', reviewId, snapshotId] as const,
  files: (reviewId: string, snapshotId: string, filter: Wire.FilterDto) =>
    [...ALL, 'files', reviewId, snapshotId, filter] as const,
  diffsOf: (reviewId: string) => [...ALL, 'diff', reviewId] as const,
  diff: (reviewId: string, snapshotId: string, path: string, options: Wire.DiffOptionsDto, extended: boolean) =>
    [...ALL, 'diff', reviewId, snapshotId, path, options, extended] as const,
  presetsAll: [...ALL, 'presets'] as const,
  presets: (root: string | null) => [...ALL, 'presets', root] as const,
  lenses: [...ALL, 'lenses'] as const,
  libraryDocuments: [...ALL, 'library-documents'] as const,
  repositorySettingsAll: [...ALL, 'repository-settings'] as const,
  repositorySettings: (root: string) => [...ALL, 'repository-settings', root] as const,
};

export const discussionKeys = {
  /** Every discussion list of one review: all of it, and each file's. */
  of: (reviewId: string) => [...gitReviewKeys.all, 'discussions', reviewId] as const,
  list: (reviewId: string, path: string | null) => [...gitReviewKeys.all, 'discussions', reviewId, path] as const,
  interdiff: (
    reviewId: string,
    path: string,
    fromSequence: number,
    latestSequence: number,
    options: Wire.DiffOptionsDto,
    extended: boolean,
  ) => [...gitReviewKeys.all, 'interdiff', reviewId, path, fromSequence, latestSequence, options, extended] as const,
};

export const forgeKeys = {
  all: [...gitReviewKeys.all, 'forge'] as const,
  hosts: [...gitReviewKeys.all, 'forge', 'hosts'] as const,
  projectsAll: [...gitReviewKeys.all, 'forge', 'projects'] as const,
  projects: (root: string) => [...gitReviewKeys.all, 'forge', 'projects', root] as const,
  /** Every change request list: what saving or removing a host makes stale. */
  listsAll: [...gitReviewKeys.all, 'forge', 'change-requests'] as const,
  list: (host: string, project: string, query: ChangeRequestQuery) =>
    [...gitReviewKeys.all, 'forge', 'change-requests', host, project, query] as const,
  /** Every linked change request: what a host's token decides whether it can be read. */
  changeRequestsAll: [...gitReviewKeys.all, 'forge', 'change-request'] as const,
  changeRequest: (reviewId: string) => [...gitReviewKeys.all, 'forge', 'change-request', reviewId] as const,
  /** Every conversation, for the same reason. */
  timelinesAll: [...gitReviewKeys.all, 'forge', 'timeline'] as const,
  timeline: (reviewId: string) => [...gitReviewKeys.all, 'forge', 'timeline', reviewId] as const,
  image: (reviewId: string, url: string) => [...gitReviewKeys.all, 'forge', 'image', reviewId, url] as const,
};
