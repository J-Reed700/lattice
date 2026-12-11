import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { renderWithApi } from '@/tests/renderWithApi';

import { ok } from '../../__tests__/fixtures';
import { ReviewChatDrafts } from '../ReviewChatDrafts';

const comment = (id: string, overrides: Partial<Wire.CommentDto> = {}) =>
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

const discussion = (id: string, comments: Wire.CommentDto[]) => ({ id, comments }) as unknown as Wire.DiscussionDto;

describe('the drafts line above the composer', () => {
  it('says how many drafts from this chat wait, and accepts them all', async () => {
    const user = userEvent.setup();
    const gitReviewDiscussions = vi.fn().mockResolvedValue(
      ok([
        discussion('d1', [comment('k1'), comment('k2', { conversationId: 'c2' })]),
        discussion('d2', [comment('k3'), comment('k4', { status: 'posted' })]),
      ]),
    );
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    renderWithApi(<ReviewChatDrafts reviewId="r1" conversationId="c1" />, { gitReviewDiscussions, gitReviewAcceptDrafts });
    expect(await screen.findByRole('status')).toHaveTextContent('2 drafts from this chat');
    expect(gitReviewDiscussions).toHaveBeenCalledWith('r1', null);

    await user.click(screen.getByRole('button', { name: 'Accept all' }));
    expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['k1', 'k3']);
  });

  it('is nothing when no draft from this chat waits', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok([discussion('d1', [comment('k1', { conversationId: 'c2' })])]));
    const { container } = renderWithApi(<ReviewChatDrafts reviewId="r1" conversationId="c1" />, { gitReviewDiscussions });
    await waitFor(() => expect(gitReviewDiscussions).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it('says one draft in the singular', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok([discussion('d1', [comment('k1')])]));
    renderWithApi(<ReviewChatDrafts reviewId="r1" conversationId="c1" />, { gitReviewDiscussions });
    expect(await screen.findByRole('status')).toHaveTextContent('1 draft from this chat');
  });
});
