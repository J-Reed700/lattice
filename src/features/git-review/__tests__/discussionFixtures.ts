import type * as Wire from '@/lib/bindings';

/** A comment as the backend lists it: the reader's own, posted. */
export const commentFixture = (over: Partial<Wire.CommentDto> = {}): Wire.CommentDto => ({
  id: 'c1',
  author: 'user',
  kind: 'comment',
  body: 'Why not a `Vec` here?',
  suggestion: null,
  status: 'posted',
  conversationId: null,
  sentAt: null,
  createdAt: 1_700_000_000_000,
  editedAt: null,
  forgeAuthor: null,
  forgeUrl: null,
  publishState: 'local',
  publishError: null,
  ...over,
});

/** The model's comment, still a draft. */
export const draftFixture = (over: Partial<Wire.CommentDto> = {}): Wire.CommentDto =>
  commentFixture({ id: 'c-draft', author: 'assistant', status: 'draft', conversationId: 'chat-1', body: 'This could overflow.', ...over });

export const anchorFixture = (over: Partial<Wire.AnchorDto> = {}): Wire.AnchorDto => ({
  snapshotId: 's1',
  side: 'head',
  path: 'src/a.rs',
  startLine: 4,
  lineCount: 2,
  ...over,
});

export const discussionFixture = (over: Partial<Wire.DiscussionDto> = {}): Wire.DiscussionDto => ({
  id: 'd1',
  anchor: anchorFixture(),
  anchorStatus: 'current',
  quoted: ['let a = 2;', '}'],
  state: 'open',
  comments: [commentFixture()],
  createdAt: 1_700_000_000_000,
  updatedAt: 1_700_000_000_000,
  origin: 'local',
  forgeUrl: null,
  ...over,
});
