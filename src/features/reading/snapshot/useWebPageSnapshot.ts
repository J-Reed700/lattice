/**
 * The frozen copy of one cited page, kept current by the backend's events.
 *
 * No polling: a capture reports every status flip and progress step through
 * `web-page-snapshot:changed`, and the cache is updated from that.
 */

import { useCallback, useEffect, useMemo } from 'react';

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { EventSchemas, listenValidated, TauriEventNames } from '@/types/events';

import { captureWebPageSnapshot, getWebPageSnapshot, type WebPageSnapshotDto } from './api';
import { normalizeSnapshotUrl } from './snapshotFrameUrl';
import { type WebPageMode, useWebPageSnapshotStore } from './webPageSnapshotStore';

export const webPageSnapshotQueryKey = (conversationId: string, url: string) =>
  ['web-page-snapshot', conversationId, url] as const;

/** Every snapshot captured in a conversation. */
export const webPageSnapshotListQueryKey = (conversationId: string) =>
  ['web-page-snapshots', conversationId] as const;

function mergeSnapshot(
  current: WebPageSnapshotDto | null | undefined,
  incoming: WebPageSnapshotDto | null,
): WebPageSnapshotDto | null {
  if (current?.status === 'ready') {
    if (incoming === null) return current;
    if (current.id === incoming.id && incoming.status === 'pending') return current;
  }
  return incoming;
}

export interface UseWebPageSnapshot {
  snapshot: WebPageSnapshotDto | null;
  /** True until the first answer about this page arrives. */
  isLoading: boolean;
  isCapturing: boolean;
  capture: () => void;
  retry: () => void;
}

export function useWebPageSnapshot(conversationId: string | null, url: string | null): UseWebPageSnapshot {
  const queryClient = useQueryClient();
  const enabled = Boolean(url);
  const queryKey = useMemo(
    () => webPageSnapshotQueryKey(conversationId ?? '', url ?? ''),
    [conversationId, url],
  );

  const query = useQuery({
    queryKey,
    queryFn: async () => {
      const snapshot = await getWebPageSnapshot(conversationId ?? '', url ?? '');
      const current = queryClient.getQueryData<WebPageSnapshotDto | null>(queryKey);
      return mergeSnapshot(current, snapshot);
    },
    enabled,
    // A missing command or a failed lookup means "show Reader", not "wait".
    retry: false,
  });

  useEffect(() => {
    if (!url) return;
    const target = normalizeSnapshotUrl(url);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listenValidated(
      TauriEventNames.WebPageSnapshot.Changed,
      EventSchemas.WebPageSnapshot.Changed,
      ({ payload }) => {
        const conversationMatches = !conversationId || payload.conversationId === conversationId;
        void queryClient.invalidateQueries({ queryKey: webPageSnapshotListQueryKey(payload.conversationId) });
        const { snapshot } = payload;
        const matches =
          payload.url === url ||
          snapshot.requestedUrl === url ||
          snapshot.finalUrl === url ||
          (target !== null &&
            (snapshot.normalizedUrl.toLowerCase() === target.toLowerCase() ||
              normalizeSnapshotUrl(snapshot.requestedUrl)?.toLowerCase() === target.toLowerCase() ||
              (snapshot.finalUrl !== null &&
                normalizeSnapshotUrl(snapshot.finalUrl)?.toLowerCase() === target.toLowerCase())));
        if (conversationMatches && matches) {
          queryClient.setQueryData<WebPageSnapshotDto | null>(queryKey, (current) =>
            mergeSnapshot(current, snapshot),
          );
        }
      },
    )
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch((err: unknown) => {
        console.error('[useWebPageSnapshot] failed to subscribe to snapshot events:', err);
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [conversationId, url, queryClient, queryKey]);

  const mutation = useMutation({
    mutationFn: (vars: { conversationId: string; url: string }) =>
      captureWebPageSnapshot(vars.conversationId, vars.url),
    onSuccess: (snapshot, vars) => {
      void queryClient.invalidateQueries({ queryKey: webPageSnapshotListQueryKey(vars.conversationId) });
      queryClient.setQueryData<WebPageSnapshotDto | null>(
        webPageSnapshotQueryKey(vars.conversationId, vars.url),
        (current) => mergeSnapshot(current, snapshot),
      );
    },
  });
  const { mutate } = mutation;
  const capture = useCallback(() => {
    if (enabled && url) {
      mutate({ conversationId: conversationId ?? '', url });
    }
  }, [conversationId, enabled, mutate, url]);

  const isCapturingCurrent =
    mutation.isPending &&
    mutation.variables?.url === url &&
    mutation.variables?.conversationId === (conversationId ?? '');

  return {
    snapshot: query.data ?? null,
    isLoading: enabled && query.isPending,
    isCapturing: isCapturingCurrent,
    capture,
    retry: capture,
  };
}

/**
 * Reader or Page for this cited page: the person's pick this session if they
 * made one, else Page when a ready frozen copy exists.
 */
export function useWebPageMode(conversationId: string | null, url: string | null) {
  const { snapshot, isLoading } = useWebPageSnapshot(conversationId, url);
  const chosen = useWebPageSnapshotStore((state) => state.mode);
  const setMode = useWebPageSnapshotStore((state) => state.setMode);
  const mode: WebPageMode = chosen ?? (snapshot?.status === 'ready' ? 'page' : 'reader');
  return { mode, setMode, snapshot, isResolving: chosen === null && isLoading };
}
