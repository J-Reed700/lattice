import type { ReactElement, ReactNode } from 'react';

import { vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { renderWithApi } from '@/tests/renderWithApi';

import { commentFixture, discussionFixture } from '../../../__tests__/discussionFixtures';
import { reviewFixture } from '../../../__tests__/fixtures';
import { forgeLabels } from '../../../model/forgeLabels';
import { ForgeReviewContext, ForgeSyncContext, type LinkedReview } from '../ForgeReviewContext';

import type { ForgeSync } from '../../../api/forge';

export const userFixture = (over: Partial<Wire.ForgeUserDto> = {}): Wire.ForgeUserDto => ({
  login: 'bob',
  name: 'Bob Stone',
  avatar: null,
  webUrl: 'https://host.test/bob',
  ...over,
});

/** What a host that can be written to allows. */
export const capabilitiesFixture = (over: Partial<Wire.ForgeCapabilitiesDto> = {}): Wire.ForgeCapabilitiesDto => ({
  approve: true,
  requestChanges: true,
  resolveThreads: true,
  multiLine: true,
  fileComments: true,
  suggestions: true,
  pendingReviews: true,
  readOnly: false,
  ...over,
});

/** What a host the token can only read from allows: nothing is written. */
export const READ_ONLY_CAPABILITIES = capabilitiesFixture({
  approve: false,
  requestChanges: false,
  resolveThreads: false,
  multiLine: false,
  fileComments: false,
  suggestions: false,
  pendingReviews: false,
  readOnly: true,
});

/** A host that can be written to, but has no "request changes". */
export const NO_REQUEST_CHANGES = capabilitiesFixture({ requestChanges: false });

export const hostFixture = (over: Partial<Wire.ForgeHostDto> = {}): Wire.ForgeHostDto => ({
  host: 'git.example.com',
  kind: 'gitlab',
  apiBase: 'https://git.example.com/api/v4',
  webBase: 'https://git.example.com',
  aliases: [],
  username: 'alice',
  readOnly: false,
  hasToken: true,
  verifiedAt: 1_700_000_000_000,
  ...over,
});

export const projectFixture = (over: Partial<Wire.ForgeProjectDto> = {}): Wire.ForgeProjectDto => ({
  host: 'git.example.com',
  kind: 'gitlab',
  path: 'team/app',
  webUrl: 'https://git.example.com/team/app',
  ...over,
});

export const refFixture = (over: Partial<Wire.ChangeRequestRefDto> = {}): Wire.ChangeRequestRefDto => ({
  host: 'git.example.com',
  project: 'team/app',
  number: 12,
  ...over,
});

export const summaryFixture = (over: Partial<Wire.ChangeRequestSummaryDto> = {}): Wire.ChangeRequestSummaryDto => ({
  ref: refFixture(),
  reference: '!12',
  title: 'Add column strip',
  author: userFixture({ login: 'alice', name: 'Alice Ng' }),
  state: 'open',
  draft: false,
  updatedAt: 1_700_000_000_000,
  reviewRequested: true,
  ...over,
});

export const changeRequestFixture = (over: Partial<Wire.ChangeRequestDto> = {}): Wire.ChangeRequestDto => ({
  ...summaryFixture(),
  descriptionMd: 'Adds the strip.\n\n![shot](https://img.test/a.png)',
  sourceBranch: 'feat/review',
  targetBranch: 'main',
  baseSha: 'a'.repeat(40),
  startSha: 'b'.repeat(40),
  headSha: 'c'.repeat(40),
  webUrl: 'https://git.example.com/team/app/-/merge_requests/12',
  labels: ['ui', 'review'],
  reviewers: [
    { user: userFixture(), verdict: 'approved' },
    { user: userFixture({ login: 'carol', name: 'Carol' }), verdict: 'changesRequested' },
  ],
  checks: { state: 'failed', passed: 11, failed: 1, pending: 0, webUrl: 'https://git.example.com/team/app/-/pipelines/9' },
  commits: 3,
  capabilities: capabilitiesFixture(),
  createdAt: 1_699_000_000_000,
  ...over,
});

/** A review linked to a change request, read from the host. */
export const linkedReviewFixture = (over: Partial<Wire.GitReviewDto> = {}): Wire.GitReviewDto =>
  reviewFixture({ id: 'r1', title: 'Add column strip', comparison: { mode: 'change_request', host: 'git.example.com', project: 'team/app', number: 12 }, changeRequest: summaryFixture(), source: 'forge', ...over });

/** A comment someone wrote on the host. */
export const forgeCommentFixture = (over: Partial<Wire.CommentDto> = {}): Wire.CommentDto =>
  commentFixture({
    id: 'fc1',
    author: 'forge',
    body: 'Should this clamp?',
    forgeAuthor: userFixture(),
    forgeUrl: 'https://git.example.com/team/app/-/merge_requests/12#note_1',
    publishState: 'published',
    publishError: null,
    ...over,
  });

/** A thread imported from the host. */
export const forgeThreadFixture = (over: Partial<Wire.DiscussionDto> = {}): Wire.DiscussionDto =>
  discussionFixture({
    id: 'ft1',
    comments: [forgeCommentFixture()],
    origin: 'forge',
    forgeUrl: 'https://git.example.com/team/app/-/merge_requests/12#note_1',
    ...over,
  });

/** A comment of the reader's own in a linked review. */
export const ownCommentFixture = (over: Partial<Wire.CommentDto> = {}): Wire.CommentDto =>
  commentFixture({ forgeAuthor: null, forgeUrl: null, publishState: 'local', publishError: null, ...over });

export const syncFixture = (over: Partial<ForgeSync> = {}): ForgeSync => ({
  status: { state: 'idle' },
  headMoved: false,
  syncNow: vi.fn().mockResolvedValue(undefined),
  ...over,
});

/** What the components of a linked review read from their provider, by default of a host that can be written to. */
export const linkedFixture = (over: Partial<LinkedReview> = {}): LinkedReview => ({
  reviewId: 'r1',
  summary: summaryFixture(),
  source: 'forge',
  labels: forgeLabels('gitlab'),
  changeRequest: changeRequestFixture(),
  problem: null,
  capabilities: capabilitiesFixture(),
  ...over,
});

type Api = Parameters<typeof renderWithApi>[1];

/** Renders `ui` as the page renders a linked review's parts: with its provider's value, and a backend of `api`. */
export function renderLinked(
  ui: ReactElement,
  { linked = linkedFixture(), sync, api = {} }: { linked?: LinkedReview | null; sync?: ForgeSync | null; api?: Api } = {},
) {
  const syncValue = sync !== undefined ? sync : linked ? syncFixture() : null;
  const wrap = (children: ReactNode) => (
    <TooltipProvider delayDuration={0}>
      <ForgeReviewContext.Provider value={linked}>
        <ForgeSyncContext.Provider value={syncValue}>{children}</ForgeSyncContext.Provider>
      </ForgeReviewContext.Provider>
    </TooltipProvider>
  );
  return renderWithApi(wrap(ui), api);
}
