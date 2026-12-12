import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import { commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { listFixture, ok, reviewFixture } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ReviewToolbar, type ReviewToolbarProps } from '../ReviewToolbar';

// The rest of the toolbar has its own tests; here it is the discussion step's controls.
vi.mock('../ComparisonTrigger', () => ({ ComparisonTrigger: () => null }));
vi.mock('../FilterBar', () => ({ FilterBar: () => null }));
vi.mock('../PresetMenu', () => ({ PresetMenu: () => null, PresetMenuDialogs: () => null }));
vi.mock('../ReviewMenu', () => ({ ReviewMenu: () => null, ReviewMenuDialogs: () => null }));
vi.mock('../ViewControls', () => ({ ViewControls: () => null }));

type Api = Parameters<typeof renderWithApi>[1];

function toolbar(over: Partial<ReviewToolbarProps> = {}, api: Api = {}) {
  const props: ReviewToolbarProps = {
    review: reviewFixture(),
    list: listFixture(['a.rs']),
    filter: EMPTY_FILTER,
    onFilterChange: vi.fn(),
    onPresetApply: vi.fn(),
    filterRequest: null,
    onFilterRequestHandled: vi.fn(),
    refreshing: false,
    onRefresh: vi.fn(),
    onDeleted: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <ReviewToolbar {...props} />
    </TooltipProvider>,
    api,
  );
  return { props, user, ...view };
}

const initialView = useReviewViewStore.getInitialState();
const initialDiscussions = useDiscussionViewStore.getInitialState();

beforeEach(() => {
  useReviewViewStore.setState(initialView, true);
  useDiscussionViewStore.setState(initialDiscussions, true);
});

describe('the chat buttons', () => {
  it('are not there until the page gives the toolbar something to do with them', () => {
    toolbar();
    expect(screen.queryByRole('button', { name: 'Chat' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review with AI' })).toBeNull();
  });

  it('show the chat button as pressed while the chat is open, with its key in the tooltip text, and toggle it', async () => {
    const onToggleChat = vi.fn();
    const { user, unmount } = toolbar({ onToggleChat, chatOpen: true });
    const button = screen.getByRole('button', { name: 'Chat' });
    expect(button).toHaveAttribute('aria-pressed', 'true');
    expect(button).toHaveAttribute('title', 'Show or hide the chat (⌘J)');
    await user.click(button);
    expect(onToggleChat).toHaveBeenCalledTimes(1);
    unmount();
    toolbar({ onToggleChat, chatOpen: false });
    expect(screen.getByRole('button', { name: 'Chat' })).toHaveAttribute('aria-pressed', 'false');
  });

  it('start a review with the model from the toolbar', async () => {
    const onReviewWithAi = vi.fn();
    const { user } = toolbar({ onReviewWithAi });
    await user.click(screen.getByRole('button', { name: 'Review with AI' }));
    expect(onReviewWithAi).toHaveBeenCalledTimes(1);
  });

  it('leave the model\'s review alone while one is being prepared', async () => {
    const onReviewWithAi = vi.fn();
    const { user } = toolbar({ onReviewWithAi, reviewWithAiBusy: true });
    const button = screen.getByRole('button', { name: 'Review with AI' });
    expect(button).toBeDisabled();
    await user.click(button);
    expect(onReviewWithAi).not.toHaveBeenCalled();
  });
});

describe('Accept all drafts', () => {
  const drafted = [
    discussionFixture({ id: 'd1', comments: [commentFixture(), draftFixture({ id: 'c-a' })] }),
    discussionFixture({ id: 'd2', comments: [draftFixture({ id: 'c-b' })] }),
    discussionFixture({ id: 'd3', state: 'resolved', comments: [commentFixture({ id: 'c-c' })] }),
  ];

  it('is not there while the review has no drafts, and the discussions are not read for it', () => {
    const gitReviewDiscussions = vi.fn();
    toolbar({ review: reviewFixture({ draftComments: 0 }) }, { gitReviewDiscussions });
    expect(screen.queryByRole('button', { name: /Accept all drafts/ })).toBeNull();
    expect(gitReviewDiscussions).not.toHaveBeenCalled();
  });

  it('accepts every draft of the review at once, and says how many there are', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok(drafted));
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    const { user } = toolbar({ review: reviewFixture({ draftComments: 2 }) }, { gitReviewDiscussions, gitReviewAcceptDrafts });
    expect(gitReviewDiscussions).toHaveBeenCalledWith('r1', null);
    const button = screen.getByRole('button', { name: 'Accept all drafts (2)' });
    // Until the drafts are read there are none to take.
    await waitFor(() => expect(button).toBeEnabled());
    await user.click(button);
    expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-a', 'c-b']);
  });
});

describe('Hide resolved', () => {
  it('is a toggle that hides resolved discussions from the columns, and shows them again', async () => {
    const { user } = toolbar();
    const button = screen.getByRole('button', { name: 'Hide resolved discussions' });
    expect(button).not.toHaveAttribute('aria-pressed');
    await user.click(button);
    expect(useDiscussionViewStore.getState().hideResolved).toBe(true);
    expect(screen.getByRole('button', { name: 'Hide resolved discussions' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: 'Hide resolved discussions' }));
    expect(useDiscussionViewStore.getState().hideResolved).toBe(false);
  });
});

describe('Refresh', () => {
  it('says in its tooltip why it is lit', () => {
    toolbar({
      review: reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 2 } }),
    });
    expect(screen.getByRole('button', { name: 'Refresh' })).toHaveAttribute('title', 'Head moved · 2 new commits (r)');
  });
});
