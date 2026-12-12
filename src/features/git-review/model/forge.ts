/**
 * A linked change request as the page reads it (design §11, §12.11): pure
 * functions over the backend's forge DTOs. The backend decides what a change
 * request is, who has said what and whether a host allows an action; this
 * words them. Anything that differs between forges is in `forgeLabels.ts`,
 * and nothing here asks which forge it is.
 */

import type * as Wire from '@/lib/bindings';
import { ErrorCode } from '@/types/api/errorCodes';

import { plural } from './format';

import type { ForgeLabels } from './forgeLabels';

export type ChangeRequestState = Wire.ChangeRequestSummaryDto['state'];
export type ChecksSummary = NonNullable<Wire.ChangeRequestDto['checks']>;
export type Reviewer = Wire.ChangeRequestDto['reviewers'][number];
export type TimelineItem = Wire.TimelineItemDto;
export type ForgeUser = Wire.ForgeUserDto;

// People ----------------------------------------------------------------------

/** The name a person goes by, else the name they sign in with. */
export const displayName = (user: Pick<ForgeUser, 'login' | 'name'>): string => {
  const name = user.name?.trim();
  return name ? name : user.login;
};

/** Two letters to stand in for a face: the first letters of the first and last word of the name, else of the login. */
export function initialsOf(user: Pick<ForgeUser, 'login' | 'name'>): string {
  const words = displayName(user)
    .split(/[\s._-]+/)
    .filter((word) => word !== '');
  const first = words[0];
  const last = words.length > 1 ? words[words.length - 1] : undefined;
  if (first === undefined) return '?';
  const letters = last === undefined ? Array.from(first).slice(0, 2).join('') : `${Array.from(first)[0] ?? ''}${Array.from(last)[0] ?? ''}`;
  return letters.toUpperCase();
}

// State, checks, reviewers ------------------------------------------------------

export type Tone = 'success' | 'danger' | 'warning' | 'accent' | 'neutral';

const STATES: Record<ChangeRequestState, { label: string; tone: Tone }> = {
  open: { label: 'Open', tone: 'success' },
  draft: { label: 'Draft', tone: 'neutral' },
  merged: { label: 'Merged', tone: 'accent' },
  closed: { label: 'Closed', tone: 'danger' },
};

export const describeState = (state: ChangeRequestState): { label: string; tone: Tone } => STATES[state];

/** Whether the change request still takes reviews: merged and closed ones keep their discussions but no new verdict. */
export const isLive = (state: ChangeRequestState): boolean => state === 'open' || state === 'draft';

const CHECK_TONES: Record<ChecksSummary['state'], Tone> = { passed: 'success', failed: 'danger', pending: 'warning' };

/** "11 passed · 1 failing · 2 running", with the tone of the whole. */
export function describeChecks(checks: ChecksSummary): { tone: Tone; text: string } {
  const parts = [
    checks.passed > 0 ? `${checks.passed.toLocaleString()} passed` : null,
    checks.failed > 0 ? `${checks.failed.toLocaleString()} failing` : null,
    checks.pending > 0 ? `${checks.pending.toLocaleString()} running` : null,
  ].filter((part): part is string => part !== null);
  return { tone: CHECK_TONES[checks.state], text: parts.join(' · ') || 'No results yet' };
}

const VERDICT_TONES: Record<Wire.ReviewerVerdictDto, Tone> = {
  approved: 'success',
  changesRequested: 'danger',
  commented: 'neutral',
  requested: 'warning',
};

export const verdictTone = (verdict: Wire.ReviewerVerdictDto): Tone => VERDICT_TONES[verdict];

/** "2 approvals", for the chat's header and the reviewers row; empty when nobody has approved. */
export function countApprovals(reviewers: readonly Reviewer[]): number {
  return reviewers.filter((reviewer) => reviewer.verdict === 'approved').length;
}

// The conversation --------------------------------------------------------------

/** Oldest first, as the conversation reads; a stable sort, so what arrived together stays in order. */
export function oldestFirst(items: readonly TimelineItem[]): TimelineItem[] {
  return items
    .map((item, at) => ({ item, at }))
    .sort((a, b) => a.item.at - b.item.at || a.at - b.at)
    .map(({ item }) => item);
}

/** One line for an item that is not a comment: a verdict, a push or a change of state. */
export function describeEvent(item: Exclude<TimelineItem, { kind: 'comment' }>, labels: ForgeLabels): string {
  switch (item.kind) {
    case 'review':
      return `${displayName(item.author)} ${reviewVerb(item.verdict)}`;
    case 'commits':
      return `${plural(item.count, 'commit', 'commits')} pushed`;
    case 'state':
      return `${item.by ? `${displayName(item.by)} ` : ''}${describeStateChange(item.state, labels)}`;
  }
}

const REVIEW_VERBS: Record<Wire.ReviewerVerdictDto, string> = {
  approved: 'approved',
  changesRequested: 'requested changes',
  commented: 'reviewed',
  requested: 'was asked to review',
};

/** What someone did with a review, after their name: "approved", "requested changes". */
export const reviewVerb = (verdict: Wire.ReviewerVerdictDto): string => REVIEW_VERBS[verdict];

function describeStateChange(state: string, labels: ForgeLabels): string {
  switch (state) {
    case 'merged':
      return `merged this ${labels.noun}`;
    case 'closed':
      return `closed this ${labels.noun}`;
    case 'open':
      return `reopened this ${labels.noun}`;
    case 'draft':
      return `marked this ${labels.noun} as a draft`;
    default:
      return `changed it to ${state}`;
  }
}

// Syncing -----------------------------------------------------------------------

/** "2 new threads · 1 updated · 1 removed": what a sync found, or `null` when it found nothing. */
export function describeSync(outcome: Wire.SyncOutcomeDto): string | null {
  const parts = [
    outcome.newThreads > 0 ? plural(outcome.newThreads, 'new thread', 'new threads') : null,
    outcome.updatedThreads > 0 ? `${outcome.updatedThreads.toLocaleString()} updated` : null,
    outcome.removedThreads > 0 ? `${outcome.removedThreads.toLocaleString()} removed` : null,
  ].filter((part): part is string => part !== null);
  return parts.length > 0 ? parts.join(' · ') : null;
}

// Hosts and their addresses ------------------------------------------------------

/**
 * Whether no code host is connected yet: none of them holds a token. The
 * backend always lists github.com and gitlab.com, ready to connect, so an
 * empty list is not what "nothing connected" looks like. `false` while the
 * hosts are still being read.
 */
export const noHostConnected = (hosts: readonly Wire.ForgeHostDto[] | undefined): boolean =>
  hosts?.every((host) => !host.hasToken) ?? false;

/** An address the host sent, when the page may link to it: `http` and `https` only, whatever else it was. */
export function webAddress(address: string | null | undefined): string | null {
  if (!address) return null;
  try {
    const { protocol } = new URL(address);
    return protocol === 'http:' || protocol === 'https:' ? address : null;
  } catch {
    return null;
  }
}

// Opening one -------------------------------------------------------------------

/** What was typed in the box that opens a change request. */
export type OpenInput =
  | { kind: 'empty' }
  | { kind: 'url'; url: string }
  | { kind: 'number'; number: number }
  | { kind: 'invalid' };

/** A link to a change request, or its number (`12`, `#12`, `!12`). */
export function parseOpenInput(text: string): OpenInput {
  const trimmed = text.trim();
  if (trimmed === '') return { kind: 'empty' };
  if (/^https?:\/\//i.test(trimmed)) {
    try {
      return { kind: 'url', url: new URL(trimmed).toString() };
    } catch {
      return { kind: 'invalid' };
    }
  }
  const digits = /^[#!]?(\d{1,9})$/.exec(trimmed)?.[1];
  const number = digits === undefined ? 0 : Number(digits);
  return number > 0 ? { kind: 'number', number } : { kind: 'invalid' };
}

/** The first word of a pasted text that is a link, for "paste a link anywhere on the page". */
export function linkIn(text: string): string | null {
  const word = text.trim();
  if (word === '' || /\s/.test(word)) return null;
  const parsed = parseOpenInput(word);
  return parsed.kind === 'url' ? parsed.url : null;
}

/** Why opening a change request failed, in a heading the person can act on; the backend's own words follow it. */
export type OpenFailure = 'no-host' | 'no-token' | 'no-access' | 'not-found' | 'other';

export function classifyOpenFailure(error: { code?: string }, host: { hasToken: boolean } | null | undefined): OpenFailure {
  if (host === null) return 'no-host';
  if (host !== undefined && !host.hasToken) return 'no-token';
  switch (error.code) {
    case ErrorCode.UNAUTHORIZED:
    case ErrorCode.PERMISSION_DENIED:
      return 'no-access';
    case ErrorCode.NOT_FOUND:
      return 'not-found';
    default:
      return 'other';
  }
}

/** The host a link or a reference names, for looking it up among the configured hosts; `null` when it isn't a link. */
export function hostOfLink(url: string): string | null {
  try {
    return new URL(url).host.toLowerCase();
  } catch {
    return null;
  }
}

/**
 * A host as people write it: `https://git.example.com/` and `Git.Example.com`
 * are one host, `git.example.com`. A port stays. Anything after the host is dropped.
 */
export function normalizeHost(input: string): string {
  const trimmed = input.trim();
  if (trimmed === '') return '';
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
  try {
    return new URL(withScheme).host.toLowerCase();
  } catch {
    return trimmed.toLowerCase();
  }
}

/** The names a host is also known by, one per comma or line: SSH config aliases. */
export function parseAliases(input: string): string[] {
  return [...new Set(input.split(/[\s,]+/).map(normalizeHost).filter((alias) => alias !== ''))];
}
