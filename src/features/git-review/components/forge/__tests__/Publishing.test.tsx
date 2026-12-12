import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { setDraft } from '@/shared/drafts/drafts';

import '@/tests/interactionDom';

import {
  capabilitiesFixture,
  linkedFixture,
  linkedReviewFixture,
  ownCommentFixture,
  READ_ONLY_CAPABILITIES,
  renderLinked,
  syncFixture,
} from './forgeFixtures';
import { discussionFixture } from '../../../__tests__/discussionFixtures';
import { failed, ok } from '../../../__tests__/fixtures';
import { useForgePublishStore } from '../../../stores/forgePublishStore';
import { SubmitReviewButton } from '../SubmitReviewButton';
import { SubmitReviewHost } from '../SubmitReviewHost';
import { TimelineComposer } from '../TimelineComposer';


type Rendered = Parameters<typeof renderLinked>[1];

const pending = (id: string) => ownCommentFixture({ id, publishState: 'pending' });
const waiting = (...ids: string[]) => ids.map((id) => discussionFixture({ id: `d-${id}`, comments: [pending(id)] }));
const timelineKey = 'git-review:timeline:r1';

beforeEach(() => {
  useForgePublishStore.setState({ submitOpen: false });
  setDraft(timelineKey, '');
  setDraft('git-review:submit:r1', '');
});

describe('a comment on the change request as a whole', () => {
  function composer(rendered: Rendered = {}) {
    const view = renderLinked(<TimelineComposer reviewId="r1" />, rendered);
    return { ...view, user: userEvent.setup() };
  }

  it('is written under the host’s own noun, and posts when asked', async () => {
    const gitReviewPostTimelineComment = vi.fn().mockResolvedValue(ok({ kind: 'comment', id: 't1', author: {}, bodyMd: 'Thanks', at: 1, webUrl: null }));
    const { user } = composer({ api: { gitReviewPostTimelineComment } });
    const field = screen.getByRole('textbox', { name: 'Comment on this merge request' });
    expect(field).toHaveAttribute('placeholder', 'Comment on this merge request…');
    expect(screen.getByRole('button', { name: 'Comment' })).toBeDisabled();
    await user.type(field, 'Thanks');
    await user.click(screen.getByRole('button', { name: 'Comment' }));
    expect(gitReviewPostTimelineComment).toHaveBeenCalledWith('r1', 'Thanks');
    await waitFor(() => expect(field).toHaveValue(''));
  });

  it('posts on ⌘↵', async () => {
    const gitReviewPostTimelineComment = vi.fn().mockResolvedValue(ok({ kind: 'comment', id: 't1', author: {}, bodyMd: 'x', at: 1, webUrl: null }));
    const { user } = composer({ api: { gitReviewPostTimelineComment } });
    await user.type(screen.getByRole('textbox'), 'Done{Meta>}{Enter}{/Meta}');
    expect(gitReviewPostTimelineComment).toHaveBeenCalledTimes(1);
  });

  it('keeps what was typed, and says why, when the host refuses', async () => {
    const { user } = composer({ api: { gitReviewPostTimelineComment: vi.fn().mockResolvedValue(failed('The change request is locked')) } });
    await user.type(screen.getByRole('textbox'), 'Thanks');
    await user.click(screen.getByRole('button', { name: 'Comment' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('The change request is locked');
    expect(screen.getByRole('textbox')).toHaveValue('Thanks');
  });

  it('is not offered where the host cannot be written to, before it has said, or outside a linked review', () => {
    for (const linked of [linkedFixture({ capabilities: READ_ONLY_CAPABILITIES }), linkedFixture({ capabilities: null }), null]) {
      const { unmount } = composer({ linked });
      expect(screen.queryByRole('textbox')).not.toBeInTheDocument();
      unmount();
    }
  });
});

describe('the button in the toolbar', () => {
  function button(rendered: Rendered = {}, list: Wire.DiscussionDto[] = waiting('a', 'b', 'c')) {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok(list));
    const view = renderLinked(<SubmitReviewButton reviewId="r1" />, { ...rendered, api: { gitReviewDiscussions, ...rendered.api } });
    return { ...view, gitReviewDiscussions, user: userEvent.setup() };
  }

  it('counts the comments waiting, and opens the dialog', async () => {
    const { user } = button();
    const submit = await screen.findByRole('button', { name: 'Submit review (3)' });
    expect(submit).toHaveAttribute('title', 'Publish your review (⌘⇧↵)');
    await user.click(submit);
    expect(useForgePublishStore.getState().submitOpen).toBe(true);
  });

  it('is there with no count when nothing is waiting, since a verdict can go alone', async () => {
    button({}, []);
    expect(await screen.findByRole('button', { name: 'Submit review' })).toBeInTheDocument();
  });

  it('counts a comment that failed, which the next submit sends again', async () => {
    button({}, [
      ...waiting('a'),
      discussionFixture({ id: 'bad', comments: [ownCommentFixture({ id: 'f', publishState: 'failed', publishError: 'No' })] }),
    ]);
    expect(await screen.findByRole('button', { name: 'Submit review (2)' })).toBeInTheDocument();
  });

  it('counts only the comments the reader has kept for the review', async () => {
    button({}, [
      ...waiting('a'),
      discussionFixture({ id: 'local', comments: [ownCommentFixture({ id: 'l', publishState: 'local' })] }),
      discussionFixture({ id: 'done', comments: [ownCommentFixture({ id: 'p', publishState: 'published' })] }),
    ]);
    expect(await screen.findByRole('button', { name: 'Submit review (1)' })).toBeInTheDocument();
  });

  it('is not there where nothing can be published: a read-only host, no capabilities yet, or no linked review', () => {
    for (const linked of [linkedFixture({ capabilities: READ_ONLY_CAPABILITIES }), linkedFixture({ capabilities: null }), null]) {
      const { unmount, gitReviewDiscussions } = button({ linked });
      expect(screen.queryByRole('button')).not.toBeInTheDocument();
      expect(gitReviewDiscussions).not.toHaveBeenCalled();
      unmount();
    }
  });
});

describe('opening the dialog', () => {
  const review = linkedReviewFixture();
  /** The toolbar's button or the key asks for the dialog. */
  const ask = () => act(() => useForgePublishStore.getState().setSubmitOpen(true));
  const host = (rendered: Rendered = {}) => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok(waiting('a')));
    return renderLinked(<SubmitReviewHost review={review} />, { ...rendered, api: { gitReviewDiscussions, ...rendered.api } });
  };

  it('shows the dialog when asked, and closes it again', async () => {
    host();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    ask();
    expect(await screen.findByRole('dialog', { name: 'Submit review' })).toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole('button', { name: 'Cancel' }));
    expect(useForgePublishStore.getState().submitOpen).toBe(false);
  });

  it('drops an ask the host cannot honour, so it does not wait for the host to be mended', async () => {
    host({ linked: linkedFixture({ capabilities: capabilitiesFixture({ readOnly: true }) }) });
    ask();
    await waitFor(() => expect(useForgePublishStore.getState().submitOpen).toBe(false));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('keeps an ask made before the host has said what it allows', () => {
    host({ linked: linkedFixture({ capabilities: null, sync: syncFixture() }) });
    ask();
    expect(useForgePublishStore.getState().submitOpen).toBe(true);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('closes with the review', () => {
    const { unmount } = host();
    ask();
    unmount();
    expect(useForgePublishStore.getState().submitOpen).toBe(false);
  });
});
