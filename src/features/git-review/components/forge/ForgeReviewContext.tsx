import { createContext, useContext, useMemo, type ReactNode } from 'react';

import type * as Wire from '@/lib/bindings';

import { useChangeRequest, useForgeHosts, useForgeSync, type ForgeSync } from '../../api/forge';
import { forgeLabels, type ForgeLabels } from '../../model/forgeLabels';

/**
 * What the components of a linked review know about its code host (design
 * §11.1): the words of its forge and what the host lets a review do. Fast-
 * changing sync state lives in `ForgeSyncContext` so sync ticks do not
 * re-render components that only read review metadata or capabilities.
 * Components read this and the DTOs; none asks which forge it is on.
 */
export interface LinkedReview {
  reviewId: string;
  summary: Wire.ChangeRequestSummaryDto;
  /** Where the code is read from: the folder, or the host's API. */
  source: Wire.GitReviewDto['source'];
  labels: ForgeLabels;
  /** The change request as the backend last read it; absent until it has loaded. */
  changeRequest: Wire.ChangeRequestDto | undefined;
  /** Why the change request couldn't be read, in the backend's words. */
  problem: string | null;
  /** What the host allows; `null` until the change request has loaded, when nothing is offered. */
  capabilities: Wire.ForgeCapabilitiesDto | null;
}

export const ForgeReviewContext = createContext<LinkedReview | null>(null);

/** Fast-changing host sync state, split from `ForgeReviewContext` so sync ticks do not re-render metadata consumers. */
export const ForgeSyncContext = createContext<ForgeSync | null>(null);

/** The linked review the component is in, or `null` in a review of local changes. */
export function useLinkedReview(): LinkedReview | null {
  return useContext(ForgeReviewContext);
}

/** Where syncing with the code host stands, or `null` outside a linked review. */
export function useForgeSyncState(): ForgeSync | null {
  return useContext(ForgeSyncContext);
}

/** The words of the host the component's review is linked to; the neutral set outside a linked review. */
export function useForgeWords(): ForgeLabels {
  return useContext(ForgeReviewContext)?.labels ?? forgeLabels(null);
}

/**
 * Wraps a review's page. For a review linked to a change request it reads the
 * change request and keeps it in step with its host (what the backend imports
 * on its own arrives with the page's other events, `useReviewEvents`); for any
 * other review it provides nothing, and asks for nothing.
 */
export function ForgeReviewProvider({ review, children }: { review: Wire.GitReviewDto | undefined; children: ReactNode }) {
  // A review that carries no change request is a review of local changes, and so is one that has not loaded yet.
  const summary = review?.changeRequest ?? null;
  const reviewId = review?.id ?? '';
  const linked = summary !== null;
  const hosts = useForgeHosts(linked);
  const changeRequest = useChangeRequest(reviewId, linked);
  const sync = useForgeSync(reviewId, linked);

  const kind = summary ? hosts.data?.find((host) => host.host === summary.ref.host)?.kind : undefined;
  const source = review?.source ?? 'local';
  const loaded = changeRequest.data;
  const problem = changeRequest.error?.message ?? null;
  const value = useMemo<LinkedReview | null>(
    () =>
      summary === null
        ? null
        : {
            reviewId,
            summary,
            source,
            labels: forgeLabels(kind),
            changeRequest: loaded,
            problem,
            capabilities: loaded?.capabilities ?? null,
          },
    [kind, loaded, problem, reviewId, source, summary],
  );
  const syncValue = linked ? sync : null;

  return (
    <ForgeReviewContext.Provider value={value}>
      <ForgeSyncContext.Provider value={syncValue}>{children}</ForgeSyncContext.Provider>
    </ForgeReviewContext.Provider>
  );
}
