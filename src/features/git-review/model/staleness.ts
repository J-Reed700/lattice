/**
 * What the page says when the repository has moved on from the round on
 * screen, and what a refresh did to the discussions (design §4.3, §6.7). The
 * words are one place's so the banner, the toolbar's Refresh and the toast
 * agree.
 */

import type * as Wire from '@/lib/bindings';

import { plural } from './format';

/** Why the review is stale, in words ("Head moved · 2 new commits"); `null` while the repository has not moved. */
export function describeStaleness({ stale, headMoved, filesChanged, newCommits }: Wire.StalenessDto): string | null {
  if (!stale) return null;
  const parts = [
    headMoved ? 'Head moved' : null,
    newCommits ? plural(newCommits, 'new commit', 'new commits') : null,
    !headMoved && filesChanged ? 'Files changed' : null,
  ].filter((part): part is string => part !== null);
  return parts.join(' · ') || 'The repository has changed';
}

/** What a refresh did, for a toast: the round it made, and what became of the discussions. */
export function describeRefreshOutcome(outcome: Wire.RefreshOutcomeDto): { title: string; message?: string } {
  const { moved, outdated, fileGone } = outcome;
  const parts = [
    moved > 0 ? plural(moved, 'discussion moved', 'discussions moved') : null,
    outdated > 0 ? `${outdated.toLocaleString()} outdated` : null,
    fileGone > 0
      ? plural(fileGone, 'discussion on a file no longer in the review', 'discussions on files no longer in the review')
      : null,
  ].filter((part): part is string => part !== null);
  const title = `Refreshed to round ${outcome.review.snapshot.sequence}`;
  return parts.length > 0 ? { title, message: parts.join(' · ') } : { title };
}

/** Whether a mutation's answer is a refresh's, for telling the reader what it did. */
export function isRefreshOutcome(value: unknown): value is Wire.RefreshOutcomeDto {
  if (typeof value !== 'object' || value === null) return false;
  const { review, moved, outdated, fileGone } = value as Record<string, unknown>;
  if (typeof review !== 'object' || review === null) return false;
  const { id, snapshot } = review as { id?: unknown; snapshot?: { sequence?: unknown } | null };
  return (
    typeof id === 'string' &&
    typeof snapshot?.sequence === 'number' &&
    typeof moved === 'number' &&
    typeof outdated === 'number' &&
    typeof fileGone === 'number'
  );
}
