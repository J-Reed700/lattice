import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import {
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { ErrorCode } from '@/types/api/errorCodes';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { discussionKeys } from './discussions';
import { REVIEW_CHANGED_EVENT } from './events';
import { gitReviewKeys } from './queries';
import { isRefreshOutcome } from '../model/staleness';

import type { ChangeRequestQuery, gitReviewForgeApi, OpenTarget } from './forgeClient';

export type { ChangeRequestQuery, OpenTarget } from './forgeClient';

/**
 * What the page reads from a code host and the entries it makes stale (design
 * §11, §12.7). The backend is the one that talks to a host: it syncs, caches
 * and keeps the tokens, so every read here is a read of what it holds, and
 * "sync" is a request that it asks the host again.
 */

type Failure = ApiError;

/** What a person fixes by changing something (a token, a link) isn't mended by asking again. */
const LOCAL_READ = { retry: false } as const;

/** Sync polls this often while the page is visible and focused (design §11.2). */
export const POLL_MS = 60_000;
/** After this many syncs in a row that found nothing, it polls less often. */
export const IDLE_RUNS_BEFORE_BACKOFF = 3;
export const BACKOFF_MS = 5 * 60_000;
/** Coming back to the page syncs again if the last one is older than this. */
const WAKE_AFTER_MS = 30_000;

/** A picture a description points at is fetched once, and an idle one is let go after ten minutes. */
const IMAGE_GC_MS = 10 * 60_000;

export const forgeKeys = {
  all: [...gitReviewKeys.all, 'forge'] as const,
  hosts: [...gitReviewKeys.all, 'forge', 'hosts'] as const,
  projectsAll: [...gitReviewKeys.all, 'forge', 'projects'] as const,
  projects: (root: string) => [...gitReviewKeys.all, 'forge', 'projects', root] as const,
  /** Every change request list: what saving or removing a host makes stale. */
  listsAll: [...gitReviewKeys.all, 'forge', 'change-requests'] as const,
  list: (host: string, project: string, query: ChangeRequestQuery) =>
    [...gitReviewKeys.all, 'forge', 'change-requests', host, project, query] as const,
  changeRequest: (reviewId: string) => [...gitReviewKeys.all, 'forge', 'change-request', reviewId] as const,
  timeline: (reviewId: string) => [...gitReviewKeys.all, 'forge', 'timeline', reviewId] as const,
  image: (reviewId: string, url: string) => [...gitReviewKeys.all, 'forge', 'image', reviewId, url] as const,
};

const invalidateAll = async (client: QueryClient, keys: readonly QueryKey[]): Promise<void> => {
  await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey })));
};

// Hosts ---------------------------------------------------------------------

/** The code hosts Lattice has been given, with who each token is for and when it last worked. */
export function useForgeHosts(enabled = true) {
  const api = useApi();
  return useQuery<Wire.ForgeHostDto[], Failure>({
    queryKey: forgeKeys.hosts,
    queryFn: async () => unwrapApiResult(await api.gitReviewForgeHosts()),
    enabled,
    staleTime: 30_000,
    ...LOCAL_READ,
  });
}

export type SaveHostArgs = Parameters<typeof gitReviewForgeApi.gitReviewSaveForgeHost>[0];

/**
 * Adds a host, or changes one. A new token can make a repository's remotes
 * resolve and a request list readable, so the project and change request
 * lists are read again with the hosts (design §12.7).
 */
export function useSaveForgeHost() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.ForgeHostDto, Failure, SaveHostArgs>({
    mutationFn: async (host) => unwrapApiResult(await api.gitReviewSaveForgeHost(host)),
    onSuccess: () => invalidateAll(client, [forgeKeys.hosts, forgeKeys.listsAll, forgeKeys.projectsAll]),
  });
}

/** Removing a host deletes its token; the reviews linked to it keep what was imported. */
export function useRemoveForgeHost() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { host: string }>({
    mutationFn: async ({ host }) => {
      unwrapApiResult(await api.gitReviewRemoveForgeHost(host));
    },
    onSuccess: () => invalidateAll(client, [forgeKeys.hosts, forgeKeys.listsAll, forgeKeys.projectsAll]),
  });
}

/** Asks the host who the token belongs to; the list shows the answer, and when it was asked. */
export function useTestForgeHost() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.ForgeUserDto, Failure, { host: string }>({
    mutationFn: async ({ host }) => unwrapApiResult(await api.gitReviewTestForgeHost(host)),
    onSettled: () => invalidateAll(client, [forgeKeys.hosts]),
  });
}

// Change requests ---------------------------------------------------------------

/** The projects of a repository's remotes on hosts Lattice is connected to; empty when none is. */
export function useForgeProjects(root: string | null, enabled = true) {
  const api = useApi();
  return useQuery<Wire.ForgeProjectDto[], Failure>({
    queryKey: forgeKeys.projects(root ?? ''),
    queryFn: async () => unwrapApiResult(await api.gitReviewForgeProjects(root ?? '')),
    enabled: enabled && root !== null,
    staleTime: 30_000,
    ...LOCAL_READ,
  });
}

/** A project's change requests that match `query`, newest activity first. */
export function useChangeRequests(project: Wire.ForgeProjectDto | null, query: ChangeRequestQuery, enabled = true) {
  const api = useApi();
  return useQuery<Wire.ChangeRequestSummaryDto[], Failure>({
    queryKey: forgeKeys.list(project?.host ?? '', project?.path ?? '', query),
    queryFn: async () => unwrapApiResult(await api.gitReviewListChangeRequests(project as Wire.ForgeProjectDto, query)),
    enabled: enabled && project !== null,
    staleTime: 30_000,
    ...LOCAL_READ,
  });
}

export interface OpenChangeRequestArgs {
  target: OpenTarget;
  /** The local clone of the project, when there is one: its code is then read from disk. */
  root?: string | null;
}

/** Opens the review of a change request, or the one that already exists (design §11.10). */
export function useOpenChangeRequest() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.GitReviewDto, Failure, OpenChangeRequestArgs>({
    mutationFn: async ({ target, root }) => unwrapApiResult(await api.gitReviewOpenChangeRequest(target, root)),
    onSuccess: async (review) => {
      client.setQueryData(gitReviewKeys.review(review.id), review);
      await invalidateAll(client, [gitReviewKeys.reviewLists]);
    },
  });
}

/**
 * The linked change request as the backend holds it. It is read again every
 * minute while the page is visible (design §12.7), and whenever a sync finds
 * something. Idle for a review that isn't linked.
 */
export function useChangeRequest(reviewId: string, enabled: boolean) {
  const api = useApi();
  return useQuery<Wire.ChangeRequestDto, Failure>({
    queryKey: forgeKeys.changeRequest(reviewId),
    queryFn: async () => unwrapApiResult(await api.gitReviewChangeRequest(reviewId)),
    enabled,
    refetchInterval: () => (document.visibilityState === 'visible' ? POLL_MS : false),
    ...LOCAL_READ,
  });
}

/** The conversation, oldest first, and whether the host held more than Lattice reads. */
export function useTimeline(reviewId: string, enabled: boolean) {
  const api = useApi();
  return useQuery<Wire.TimelineDto, Failure>({
    queryKey: forgeKeys.timeline(reviewId),
    queryFn: async () => unwrapApiResult(await api.gitReviewTimeline(reviewId)),
    enabled,
    ...LOCAL_READ,
  });
}

/**
 * The pictures a description asked for, fetched by the backend (design §13).
 * Nothing is fetched until `enabled` ("Load images"); each picture is its own
 * entry, so one that fails doesn't take the others with it.
 */
export function useRemoteImages(reviewId: string, urls: readonly string[], enabled: boolean) {
  const api = useApi();
  return useQueries({
    queries: urls.map((url) => ({
      queryKey: forgeKeys.image(reviewId, url),
      queryFn: async () => unwrapApiResult(await api.gitReviewLoadRemoteImage(reviewId, url)),
      enabled,
      staleTime: Infinity,
      gcTime: IMAGE_GC_MS,
      ...LOCAL_READ,
    })),
  });
}

// Syncing -------------------------------------------------------------------------

/**
 * What a sync that found something makes stale: the change request, its
 * conversation and the discussions, and with them the counts the file list and
 * the review's totals show. A new head is not read in: the round is pinned
 * until the reader refreshes (design §4.3).
 */
export function applyForgeChanged(client: QueryClient, reviewId: string): Promise<void> {
  return invalidateAll(client, [
    forgeKeys.changeRequest(reviewId),
    forgeKeys.timeline(reviewId),
    discussionKeys.of(reviewId),
    gitReviewKeys.filesOf(reviewId),
    gitReviewKeys.review(reviewId),
  ]);
}

/** Asks the host what changed and imports it. */
export function useSyncForge() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.SyncOutcomeDto, Failure, { reviewId: string }>({
    mutationFn: async ({ reviewId }) => unwrapApiResult(await api.gitReviewSyncForge(reviewId)),
    onSuccess: (outcome, { reviewId }) => (outcome.changed ? applyForgeChanged(client, reviewId) : undefined),
  });
}

/** What the toolbar says of syncing. */
export type SyncStatus =
  | { state: 'idle' }
  | { state: 'syncing' }
  | { state: 'synced'; at: number; outcome: Wire.SyncOutcomeDto }
  | { state: 'failed'; at: number; message: string; rateLimited: boolean; retryAt: number };

export interface ForgeSync {
  status: SyncStatus;
  /** The change request has new commits since the round on screen, as the last sync saw it. */
  headMoved: boolean;
  /** Syncs now, after one that is under way. */
  syncNow: () => Promise<void>;
}

const NO_SYNC = async (): Promise<void> => undefined;

/**
 * Keeps a linked review in step with its host (design §11.2): a sync when the
 * page opens, then every minute while the page is visible and focused, and
 * again when the reader comes back to it. After three syncs in a row that
 * found nothing it backs off to five minutes, and a sync the reader asks for
 * starts the count again. Idle unless `enabled`.
 */
export function useForgeSync(reviewId: string, enabled: boolean): ForgeSync {
  const client = useQueryClient();
  const { mutateAsync } = useSyncForge();
  const [status, setStatus] = useState<SyncStatus>({ state: 'idle' });
  const [headMoved, setHeadMoved] = useState(false);
  const run = useRef<() => Promise<void>>(NO_SYNC);

  useEffect(() => {
    if (!enabled) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let quiet = 0;
    let lastAt = 0;
    /** How long to wait after the sync that just ended: a host that asked us to slow down is left alone for the long wait. */
    let wait = POLL_MS;
    let running: Promise<void> | null = null;

    const interval = () => (quiet >= IDLE_RUNS_BEFORE_BACKOFF ? BACKOFF_MS : POLL_MS);
    const here = () => document.visibilityState === 'visible' && document.hasFocus();

    const arm = (after: number) => {
      clearTimeout(timer);
      if (!stopped) timer = setTimeout(() => void tick(), after);
    };

    const once = (): Promise<void> => {
      setStatus({ state: 'syncing' });
      const started = mutateAsync({ reviewId }).then(
        (outcome) => {
          lastAt = Date.now();
          quiet = outcome.changed ? 0 : quiet + 1;
          wait = interval();
          if (stopped) return;
          setHeadMoved(outcome.headMoved);
          setStatus({ state: 'synced', at: lastAt, outcome });
        },
        (error: Failure) => {
          lastAt = Date.now();
          if (stopped) return;
          const rateLimited = error.code === ErrorCode.RATE_LIMIT_EXCEEDED;
          wait = rateLimited ? BACKOFF_MS : interval();
          setStatus({ state: 'failed', at: lastAt, message: error.message, rateLimited, retryAt: lastAt + wait });
        },
      );
      running = started.finally(() => {
        running = null;
        arm(wait);
      });
      return running;
    };

    /** A sync after the one under way, so an answer that was asked for before a refresh is never the one shown after it. */
    const sync = (fresh: boolean): Promise<void> => {
      if (fresh) quiet = 0;
      return running ? running.then(once) : once();
    };

    const tick = async (): Promise<void> => {
      if (stopped) return;
      if (here()) await sync(false);
      else arm(POLL_MS);
    };

    const wake = () => {
      if (here() && Date.now() - lastAt > WAKE_AFTER_MS) void sync(true);
    };

    // A refresh or a new comparison reads a new round: what the host says of it is asked again at once.
    const unfollow = client.getMutationCache().subscribe((event) => {
      if (event.type !== 'updated' || event.action.type !== 'success') return;
      const done: unknown = event.action.data;
      if (isRefreshOutcome(done) && done.review.id === reviewId) void sync(true);
    });

    run.current = () => sync(true);
    void sync(true);
    window.addEventListener('focus', wake);
    document.addEventListener('visibilitychange', wake);
    return () => {
      unfollow();
      stopped = true;
      clearTimeout(timer);
      run.current = NO_SYNC;
      window.removeEventListener('focus', wake);
      document.removeEventListener('visibilitychange', wake);
    };
  }, [client, enabled, mutateAsync, reviewId]);

  const syncNow = useCallback(() => run.current(), []);
  return useMemo(() => ({ status, headMoved, syncNow }), [headMoved, status, syncNow]);
}

/**
 * `git-review://changed` with `forgeChanged`: a sync that found something
 * (the backend runs them too, not only the page) makes the change request,
 * its conversation and the discussions stale. The page's own events hook
 * handles every other flag of the same event.
 */
export function useForgeEvents(reviewId: string, enabled: boolean): void {
  const client = useQueryClient();
  useEffect(() => {
    if (!enabled) return;
    const listening = listen<unknown>(REVIEW_CHANGED_EVENT, (event) => {
      const payload = event.payload;
      if (typeof payload !== 'object' || payload === null) return;
      const { reviewId: from, forgeChanged } = payload as { reviewId?: unknown; forgeChanged?: unknown };
      if (from === reviewId && forgeChanged === true) void applyForgeChanged(client, reviewId);
    }).catch(() => () => undefined);
    return () => void listening.then((unlisten) => unlisten());
  }, [client, enabled, reviewId]);
}
