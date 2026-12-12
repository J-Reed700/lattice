import { createContext, useContext, useMemo, type ReactNode } from 'react';

import type * as Wire from '@/lib/bindings';

import {
  useChangeRequest,
  useForgeEvents,
  useForgeHosts,
  useForgeSync,
  type ForgeSync,
} from '../../api/forge';
import { forgeLabels, type ForgeLabels } from '../../model/forgeLabels';

/**
 * What the components of a linked review know about its code host (design
 * §11.1): the words of its forge, what the host lets a review do, and where
 * syncing stands. Components read this and the DTOs; none asks which forge it
 * is on.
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
  sync: ForgeSync;
}

export const ForgeReviewContext = createContext<LinkedReview | null>(null);

/** The linked review the component is in, or `null` in a review of local changes. */
export function useLinkedReview(): LinkedReview | null {
  return useContext(ForgeReviewContext);
}

/** The words of the host the component's review is linked to; the neutral set outside a linked review. */
export function useForgeWords(): ForgeLabels {
  return useContext(ForgeReviewContext)?.labels ?? forgeLabels(null);
}

/**
 * Wraps a review's page. For a review linked to a change request it reads the
 * change request, keeps it in step with its host and listens for what the
 * backend imports on its own; for any other review it provides nothing, and
 * asks for nothing.
 */
export function ForgeReviewProvider({ review, children }: { review: Wire.GitReviewDto | undefined; children: ReactNode }) {
  // A review that carries no change request is a review of local changes, and so is one that has not loaded yet.
  const summary = review?.changeRequest ?? null;
  const reviewId = review?.id ?? '';
  const linked = summary !== null;
  const hosts = useForgeHosts(linked);
  const changeRequest = useChangeRequest(reviewId, linked);
  const sync = useForgeSync(reviewId, linked);
  useForgeEvents(reviewId, linked);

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
            sync,
          },
    [kind, loaded, problem, reviewId, source, summary, sync],
  );

  return <ForgeReviewContext.Provider value={value}>{children}</ForgeReviewContext.Provider>;
}
