import type * as Wire from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

/** Which change requests a list asks for: they combine, a request must satisfy every one that is set. */
export type ChangeRequestQuery = Wire.ChangeRequestQueryDto;

/** What opens a change request: the link a person pasted, or its host, project and number. */
export type OpenTarget = { url: string; ref?: never } | { ref: Wire.ChangeRequestRefDto; url?: never };

/**
 * The `git_review` commands that read from a code host (design §11.10): which
 * hosts Lattice is connected to, the change requests of a project, and one
 * change request with its conversation. The backend holds every token and
 * makes every request to a host; nothing here, and nothing in the page, talks
 * to one. Kept apart from `client.ts` so the two stay small, and spread into
 * it so every method is on the app's API like the others. What writes to a
 * host is `forgePublishClient.ts`.
 */
export const gitReviewForgeApi = {
  /** The hosts Lattice has been given, with who each token is for. Never a token. */
  gitReviewForgeHosts: (): Promise<ApiResult<Wire.ForgeHostDto[]>> => apiCall('git_review_forge_hosts'),

  /**
   * Adds a host or changes it. The token, when given, goes to the keychain and is never sent back. Left out, the
   * host's address and whether it is read-only stay as they were.
   */
  gitReviewSaveForgeHost: (host: {
    host: string;
    kind: Wire.ForgeKindDto;
    apiBase?: string | null;
    aliases?: string[];
    token?: string | null;
    /** `true` keeps Lattice from publishing to this host, whatever its token could do. */
    readOnly?: boolean | null;
  }): Promise<ApiResult<Wire.ForgeHostDto>> =>
    apiCall('git_review_save_forge_host', {
      host: host.host,
      kind: host.kind,
      apiBase: host.apiBase ?? null,
      aliases: host.aliases ?? [],
      token: host.token ?? null,
      readOnly: host.readOnly ?? null,
    }),

  /** Forgets a host, and deletes its token from the keychain. */
  gitReviewRemoveForgeHost: (host: string): Promise<ApiResult<null>> => apiCall('git_review_remove_forge_host', { host }),

  /** Asks the host who the token belongs to. */
  gitReviewTestForgeHost: (host: string): Promise<ApiResult<Wire.ForgeUserDto>> =>
    apiCall('git_review_test_forge_host', { host }),

  /** The code-host projects of a repository's remotes: one per remote that names a host Lattice is connected to. */
  gitReviewForgeProjects: (root: string): Promise<ApiResult<Wire.ForgeProjectDto[]>> =>
    apiCall('git_review_forge_projects', { root }),

  gitReviewListChangeRequests: (
    project: Wire.ForgeProjectDto,
    query: ChangeRequestQuery,
  ): Promise<ApiResult<Wire.ChangeRequestSummaryDto[]>> => apiCall('git_review_list_change_requests', { project, query }),

  /** Opens (or finds) the review of a change request, by link or by reference; `root` is the local clone, when there is one. */
  gitReviewOpenChangeRequest: (target: OpenTarget, root?: string | null): Promise<ApiResult<Wire.GitReviewDto>> =>
    apiCall('git_review_open_change_request', {
      url: target.url ?? null,
      changeRequest: target.ref ?? null,
      root: root ?? null,
    }),

  /** The linked change request as the backend last read it. */
  gitReviewChangeRequest: (reviewId: string): Promise<ApiResult<Wire.ChangeRequestDto>> =>
    apiCall('git_review_change_request', { reviewId }),

  /** Its conversation, oldest first: comments, review verdicts, pushes and changes of state. */
  gitReviewTimeline: (reviewId: string): Promise<ApiResult<Wire.TimelineDto>> =>
    apiCall('git_review_timeline', { reviewId }),

  /** Asks the host what changed and imports it: the change request, its conversation and its code threads. */
  gitReviewSyncForge: (reviewId: string): Promise<ApiResult<Wire.SyncOutcomeDto>> =>
    apiCall('git_review_sync_forge', { reviewId }),

  /** A picture a description or comment points at, fetched by the backend so the page never contacts the host. A data URL. */
  gitReviewLoadRemoteImage: (reviewId: string, url: string): Promise<ApiResult<string>> =>
    apiCall('git_review_load_remote_image', { reviewId, url }),
};
