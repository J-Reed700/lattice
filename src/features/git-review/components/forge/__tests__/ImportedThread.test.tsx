import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { setDraft } from '@/shared/drafts/drafts';

import '@/tests/interactionDom';

import {
  capabilitiesFixture,
  forgeCommentFixture,
  forgeThreadFixture,
  linkedFixture,
  ownCommentFixture,
  READ_ONLY_CAPABILITIES,
  renderLinked,
  userFixture,
} from './forgeFixtures';
import { discussionFixture } from '../../../__tests__/discussionFixtures';
import { failed, ok } from '../../../__tests__/fixtures';
import { forgeLabels } from '../../../model/forgeLabels';
import { DiscussionWidget, replyDraftKey, type DiscussionWidgetProps } from '../../DiscussionWidget';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div data-testid="markdown">{content}</div>,
}));

type Rendered = Parameters<typeof renderLinked>[1];

function thread(discussion: Wire.DiscussionDto, rendered: Rendered = {}, props: Partial<DiscussionWidgetProps> = {}) {
  const view = renderLinked(
    <DiscussionWidget
      discussion={discussion}
      reviewId="r1"
      folded={false}
      focused={false}
      onToggleFold={vi.fn()}
      onFocusDiscussion={vi.fn()}
      {...props}
    />,
    rendered,
  );
  return { ...view, user: userEvent.setup() };
}

beforeEach(() => {
  setDraft(replyDraftKey('ft1'), '');
  setDraft(replyDraftKey('d1'), '');
});

describe('a thread imported from the host', () => {
  it('shows who wrote each comment, when, and a link to it on the host', () => {
    thread(forgeThreadFixture());
    const comment = document.querySelector<HTMLElement>('[data-comment="fc1"]') as HTMLElement;
    expect(within(comment).getByText('Bob Stone')).toBeInTheDocument();
    expect(within(comment).getByText('@bob')).toBeInTheDocument();
    expect(within(comment).getByRole('link', { name: /on GitLab/ })).toHaveAttribute(
      'href',
      'https://git.example.com/team/app/-/merge_requests/12#note_1',
    );
    expect(within(comment).getByTestId('markdown')).toHaveTextContent('Should this clamp?');
    // It is the host's comment, not the reader's: nobody edits or deletes it here.
    expect(screen.queryByRole('button', { name: 'Edit comment' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Delete comment' })).not.toBeInTheDocument();
    expect(screen.queryByText('You')).not.toBeInTheDocument();
  });

  it('draws a picture only when the backend sent one, and initials otherwise', () => {
    const { container } = thread(
      forgeThreadFixture({
        comments: [
          forgeCommentFixture({ id: 'a', forgeAuthor: userFixture({ login: 'bob', name: 'Bob Stone', avatar: 'data:image/png;base64,AAAA' }) }),
          forgeCommentFixture({ id: 'b', forgeAuthor: userFixture({ login: 'eve', name: 'Eve Adams', avatar: 'https://avatars.test/eve.png' }) }),
          forgeCommentFixture({ id: 'c', forgeAuthor: userFixture({ login: 'kim', name: null, avatar: null }) }),
        ],
      }),
    );
    const sources = [...container.querySelectorAll('img')].map((image) => image.getAttribute('src'));
    // An address on a host is never drawn: the page makes no request to one.
    expect(sources).toEqual(['data:image/png;base64,AAAA']);
    expect(screen.getByText('EA')).toBeInTheDocument();
    expect(screen.getByText('KI')).toBeInTheDocument();
  });

  it('shows a suggestion as a change', () => {
    thread(forgeThreadFixture({ comments: [forgeCommentFixture({ suggestion: 'let a = 2;' })] }));
    expect(screen.getByText('Suggested change')).toBeInTheDocument();
    expect(screen.getByText('let a = 2;')).toBeInTheDocument();
  });

  it('is checked before it is drawn: its pictures are links, and a link it should not follow is only words', () => {
    thread(forgeThreadFixture({ comments: [forgeCommentFixture({ body: 'See ![shot](https://img.test/a.png) and [x](javascript:alert(1))' })] }));
    expect(screen.getByTestId('markdown')).toHaveTextContent('See [shot](https://img.test/a.png) and x');
  });

  it('says it is resolved', () => {
    thread(forgeThreadFixture({ state: 'resolved' }));
    expect(screen.getByText('Resolved')).toBeInTheDocument();
  });

  it('quotes the lines it was written on when the host says they have changed', () => {
    thread(forgeThreadFixture({ anchorStatus: 'outdated', quoted: ['let a = 2;', '}'] }));
    expect(screen.getByText('The lines this was written on have changed since.')).toBeInTheDocument();
    expect(screen.getByLabelText('The lines it was written on')).toHaveTextContent('let a = 2;');
  });

  it('names who the host says wrote it with the words of its own forge', () => {
    thread(forgeThreadFixture(), { linked: linkedFixture({ labels: forgeLabels('github') }) });
    expect(screen.getByRole('link', { name: /on GitHub/ })).toBeInTheDocument();
  });

  it('is drawn with a neutral name for the host outside a linked review', () => {
    thread(forgeThreadFixture(), { linked: null });
    expect(screen.getByRole('link', { name: /on the code host/ })).toBeInTheDocument();
  });
});

describe('answering a thread on the host, by what the host allows', () => {
  it.each([
    ['everything', capabilitiesFixture(), { reply: true, resolve: true }],
    ['no resolving', capabilitiesFixture({ resolveThreads: false }), { reply: true, resolve: false }],
    ['only reading', READ_ONLY_CAPABILITIES, { reply: false, resolve: false }],
  ])('offers what a host that allows %s offers', (_name, capabilities, expected) => {
    thread(forgeThreadFixture(), { linked: linkedFixture({ capabilities }) });
    expect(screen.queryByRole('button', { name: 'Reply' }) !== null).toBe(expected.reply);
    expect(screen.queryByRole('button', { name: 'Resolve' }) !== null).toBe(expected.resolve);
  });

  it('offers neither before the change request has loaded, or outside a linked review', () => {
    const { unmount } = thread(forgeThreadFixture(), { linked: linkedFixture({ capabilities: null, changeRequest: undefined }) });
    expect(screen.queryByRole('button', { name: 'Reply' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Resolve' })).not.toBeInTheDocument();
    unmount();
    thread(forgeThreadFixture(), { linked: null });
    expect(screen.queryByRole('button', { name: 'Reply' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Resolve' })).not.toBeInTheDocument();
  });

  it('resolves it on the host, not in Lattice alone, and reopens it there', async () => {
    const gitReviewSetForgeResolved = vi.fn().mockResolvedValue(ok(forgeThreadFixture({ state: 'resolved' })));
    const gitReviewSetDiscussionState = vi.fn();
    const { user, unmount } = thread(forgeThreadFixture(), { api: { gitReviewSetForgeResolved, gitReviewSetDiscussionState } });
    await user.click(screen.getByRole('button', { name: 'Resolve' }));
    expect(gitReviewSetForgeResolved).toHaveBeenCalledWith('ft1', true);
    unmount();
    thread(forgeThreadFixture({ state: 'resolved' }), { api: { gitReviewSetForgeResolved, gitReviewSetDiscussionState } });
    await userEvent.setup().click(screen.getByRole('button', { name: 'Reopen' }));
    expect(gitReviewSetForgeResolved).toHaveBeenLastCalledWith('ft1', false);
    expect(gitReviewSetDiscussionState).not.toHaveBeenCalled();
  });

  it('says why a thread could not be resolved, beside the button', async () => {
    const gitReviewSetForgeResolved = vi.fn().mockResolvedValue(failed('GitLab says the token is not allowed to do that.'));
    const { user } = thread(forgeThreadFixture(), { api: { gitReviewSetForgeResolved } });
    await user.click(screen.getByRole('button', { name: 'Resolve' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('GitLab says the token is not allowed to do that.');
  });

  it('replies add to the review being built, and join the host’s thread when it is submitted', async () => {
    const mine = ownCommentFixture({ id: 'mine', publishState: 'local', createdAt: 1_800_000_000_000, body: 'Yes, clamp it' });
    const gitReviewAddComment = vi.fn().mockResolvedValue(ok(forgeThreadFixture({ comments: [forgeCommentFixture(), mine] })));
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    const { user } = thread(forgeThreadFixture(), { api: { gitReviewAddComment, gitReviewSetPublishMode } });
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'Yes, clamp it');
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    expect(gitReviewAddComment).toHaveBeenCalledWith('ft1', 'comment', 'Yes, clamp it', null);
    await vi.waitFor(() => expect(gitReviewSetPublishMode).toHaveBeenCalledWith(['mine'], 'pending'));
  });

  it('keeps a reply’s unsent words for the reader to come back to', () => {
    setDraft(replyDraftKey('ft1'), 'half a reply');
    thread(forgeThreadFixture());
    expect(screen.getByRole('textbox', { name: 'Reply' })).toHaveValue('half a reply');
  });
});

describe('a discussion of the reader’s own in a linked review', () => {
  it('resolves in Lattice, since nobody on the host has seen it', async () => {
    const gitReviewSetDiscussionState = vi.fn().mockResolvedValue(ok(discussionFixture({ state: 'resolved' })));
    const gitReviewSetForgeResolved = vi.fn();
    const { user } = thread(discussionFixture({ origin: 'local', forgeUrl: null }), { api: { gitReviewSetDiscussionState, gitReviewSetForgeResolved } });
    await user.click(screen.getByRole('button', { name: 'Resolve' }));
    expect(gitReviewSetDiscussionState).toHaveBeenCalledWith('d1', 'resolved');
    expect(gitReviewSetForgeResolved).not.toHaveBeenCalled();
  });

  it('keeps a reply in Lattice: the host takes a reply into a thread it has, and this one is not on it', async () => {
    const mine = ownCommentFixture({ id: 'mine', publishState: 'local', createdAt: 1_800_000_000_000 });
    const gitReviewAddComment = vi.fn().mockResolvedValue(ok(discussionFixture({ origin: 'local', comments: [ownCommentFixture({ id: 'c1' }), mine] })));
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    const { user } = thread(discussionFixture({ origin: 'local', forgeUrl: null }), { api: { gitReviewAddComment, gitReviewSetPublishMode } });
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'Agreed');
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await vi.waitFor(() => expect(gitReviewAddComment).toHaveBeenCalled());
    expect(gitReviewSetPublishMode).not.toHaveBeenCalled();
  });

  it('is not gathered into a review when the host cannot be written to, nor outside a linked review', async () => {
    const mine = ownCommentFixture({ id: 'mine', publishState: 'local', createdAt: 1_800_000_000_000 });
    const answer = ok(discussionFixture({ comments: [ownCommentFixture({ id: 'c1' }), mine] }));
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    for (const linked of [linkedFixture({ capabilities: READ_ONLY_CAPABILITIES }), null]) {
      const gitReviewAddComment = vi.fn().mockResolvedValue(answer);
      const { user, unmount } = thread(discussionFixture(), { linked, api: { gitReviewAddComment, gitReviewSetPublishMode } });
      await user.click(screen.getByRole('button', { name: 'Reply' }));
      await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'Agreed');
      await user.click(screen.getByRole('button', { name: 'Reply' }));
      await vi.waitFor(() => expect(gitReviewAddComment).toHaveBeenCalled());
      unmount();
    }
    expect(gitReviewSetPublishMode).not.toHaveBeenCalled();
  });
});
