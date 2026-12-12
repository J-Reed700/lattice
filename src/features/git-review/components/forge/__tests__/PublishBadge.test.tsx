import { act, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import '@/tests/interactionDom';

import type * as Wire from '@/lib/bindings';

import {
  capabilitiesFixture,
  forgeCommentFixture,
  linkedFixture,
  ownCommentFixture,
  READ_ONLY_CAPABILITIES,
  renderLinked,
} from './forgeFixtures';
import { commentFixture, discussionFixture, draftFixture } from '../../../__tests__/discussionFixtures';
import { failed, ok } from '../../../__tests__/fixtures';
import { PublishBadge } from '../PublishBadge';


type Rendered = Parameters<typeof renderLinked>[1];

/** `comment` is the first comment of a discussion of the reader's own, unless `discussion` says otherwise. */
function badge(comment: Wire.CommentDto, rendered: Rendered = {}, discussion = discussionFixture({ comments: [comment] })) {
  const view = renderLinked(<PublishBadge reviewId="r1" discussion={discussion} comment={comment} />, rendered);
  return { ...view, user: userEvent.setup() };
}

const own = (publishState: Wire.CommentDto['publishState'], over: Partial<Wire.CommentDto> = {}) =>
  ownCommentFixture({ id: 'c1', publishState, ...over });

describe('where a comment of yours stands', () => {
  it('says a comment that has gone nowhere is only in Lattice, and offers to add it to the review or post it now', () => {
    badge(own('local'));
    expect(screen.getByText('Only in Lattice')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Add to review' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Comment now' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Keep local' })).not.toBeInTheDocument();
  });

  it('stands for a draft of the model’s you have accepted as for any comment of yours', () => {
    badge(own('pending', { author: 'assistant', status: 'posted' }));
    expect(screen.getByText('Posts with your review')).toBeInTheDocument();
  });

  it('says a gathered comment posts with the review, and offers to post it now or keep it to Lattice', () => {
    badge(own('pending'));
    expect(screen.getByText('Posts with your review')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Comment now' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Keep local' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Add to review' })).not.toBeInTheDocument();
  });

  it('links a published comment to where it is on the host, and offers nothing more', () => {
    badge(own('published', { forgeUrl: 'https://git.example.com/team/app/-/merge_requests/12#note_9' }));
    expect(screen.getByText('Published')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Open the comment on GitLab' })).toHaveAttribute(
      'href',
      'https://git.example.com/team/app/-/merge_requests/12#note_9',
    );
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });

  it('says why a comment failed, in the host’s words, and offers to try again or to keep it to Lattice', () => {
    badge(own('failed', { publishError: 'The lines are not in the diff' }));
    expect(screen.getByText('Failed')).toBeInTheDocument();
    expect(screen.getByText('The lines are not in the diff')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Keep local' })).toBeInTheDocument();
    // It goes with the next review as it is: there is nothing to add it to.
    expect(screen.queryByRole('button', { name: 'Add to review' })).not.toBeInTheDocument();
  });
});

describe('what it does', () => {
  it('adds a comment to the review, or keeps it to Lattice, without asking the host', async () => {
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    const gitReviewCommentNow = vi.fn();
    const added = badge(own('local'), { api: { gitReviewSetPublishMode, gitReviewCommentNow } });
    await added.user.click(screen.getByRole('button', { name: 'Add to review' }));
    expect(gitReviewSetPublishMode).toHaveBeenLastCalledWith(['c1'], 'pending');
    added.unmount();

    const kept = badge(own('pending'), { api: { gitReviewSetPublishMode, gitReviewCommentNow } });
    await kept.user.click(screen.getByRole('button', { name: 'Keep local' }));
    expect(gitReviewSetPublishMode).toHaveBeenLastCalledWith(['c1'], 'local');
    expect(gitReviewCommentNow).not.toHaveBeenCalled();
  });

  it('posts a comment now, and again after it failed', async () => {
    const gitReviewCommentNow = vi.fn().mockResolvedValue(ok(own('published')));
    const first = badge(own('local'), { api: { gitReviewCommentNow } });
    await first.user.click(screen.getByRole('button', { name: 'Comment now' }));
    expect(gitReviewCommentNow).toHaveBeenLastCalledWith('c1', false);
    first.unmount();
    const retry = badge(own('failed', { publishError: 'No' }), { api: { gitReviewCommentNow } });
    await retry.user.click(screen.getByRole('button', { name: 'Retry' }));
    expect(gitReviewCommentNow).toHaveBeenCalledTimes(2);
  });

  it('posts a comment the host refused for its lines as a comment on its file, where the host takes those', async () => {
    const gitReviewCommentNow = vi.fn().mockResolvedValue(ok(own('published')));
    const { user, unmount } = badge(own('failed', { publishError: 'Re-anchor or post as a file comment' }), { api: { gitReviewCommentNow } });
    await user.click(screen.getByRole('button', { name: 'Post as file comment' }));
    expect(gitReviewCommentNow).toHaveBeenCalledWith('c1', true);
    unmount();
    badge(own('failed'), { linked: linkedFixture({ capabilities: capabilitiesFixture({ fileComments: false }) }) });
    expect(screen.queryByRole('button', { name: 'Post as file comment' })).not.toBeInTheDocument();
  });

  it('offers no comment on a file for a reply, which is posted into its thread', () => {
    const reply = own('failed', { id: 'c2' });
    badge(reply, {}, discussionFixture({ comments: [commentFixture({ id: 'c1' }), reply] }));
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Post as file comment' })).not.toBeInTheDocument();
  });

  it('shows what the host answered when it refuses, beside the comment', async () => {
    const { user } = badge(own('local'), { api: { gitReviewCommentNow: vi.fn().mockResolvedValue(failed('New commits since this round')) } });
    await user.click(screen.getByRole('button', { name: 'Comment now' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('New commits since this round');
  });

  it('leaves the buttons alone while one is working', async () => {
    let finish: (value: unknown) => void = () => undefined;
    const gitReviewCommentNow = vi.fn().mockReturnValue(new Promise((resolve) => (finish = resolve)));
    const { user } = badge(own('local'), { api: { gitReviewCommentNow } });
    await user.click(screen.getByRole('button', { name: 'Comment now' }));
    expect(screen.getByRole('button', { name: 'Add to review' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Comment now' })).toBeDisabled();
    await act(async () => {
      finish(ok(own('published')));
    });
  });
});

describe('where there is nothing to show', () => {
  it('shows nothing outside a linked review', () => {
    badge(own('local'), { linked: null });
    expect(screen.queryByText('Only in Lattice')).not.toBeInTheDocument();
  });

  it('shows nothing when the host can only be read, or before the change request has loaded', () => {
    const { unmount } = badge(own('local'), { linked: linkedFixture({ capabilities: READ_ONLY_CAPABILITIES }) });
    expect(screen.queryByText('Only in Lattice')).not.toBeInTheDocument();
    unmount();
    badge(own('local'), { linked: linkedFixture({ capabilities: null }) });
    expect(screen.queryByText('Only in Lattice')).not.toBeInTheDocument();
  });

  it('shows nothing on what is not the reader’s to publish: the host’s own comments, or the model’s drafts', () => {
    const { unmount } = badge(forgeCommentFixture());
    expect(screen.queryByText('Published')).not.toBeInTheDocument();
    unmount();
    badge(draftFixture({ publishState: 'local' }));
    expect(screen.queryByText('Only in Lattice')).not.toBeInTheDocument();
  });
});
