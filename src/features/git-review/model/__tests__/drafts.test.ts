import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { describeDrafts, draftsFromChat } from '../drafts';

const comment = (id: string, overrides: Partial<Wire.CommentDto> = {}): Wire.CommentDto =>
  ({
    id,
    author: 'assistant',
    kind: 'comment',
    body: 'Looks wrong',
    suggestion: null,
    status: 'draft',
    conversationId: 'c1',
    sentAt: null,
    createdAt: 1,
    editedAt: null,
    ...overrides,
  }) as Wire.CommentDto;

const discussion = (id: string, comments: Wire.CommentDto[]): Wire.DiscussionDto =>
  ({ id, comments }) as unknown as Wire.DiscussionDto;

describe('the drafts waiting from one chat', () => {
  it("are the assistant's unposted comments written in that conversation", () => {
    const found = draftsFromChat(
      [
        discussion('d1', [comment('k1'), comment('k2', { status: 'posted' })]),
        discussion('d2', [comment('k3', { author: 'user' }), comment('k4', { conversationId: 'c2' }), comment('k5')]),
      ],
      'c1',
    );
    expect(found).toEqual(['k1', 'k5']);
  });

  it('are none when the review has no discussions', () => {
    expect(draftsFromChat([], 'c1')).toEqual([]);
  });

  it('are counted in words', () => {
    expect(describeDrafts(1)).toBe('1 draft from this chat');
    expect(describeDrafts(3)).toBe('3 drafts from this chat');
  });
});
