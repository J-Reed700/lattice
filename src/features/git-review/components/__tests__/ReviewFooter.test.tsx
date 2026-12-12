import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import { discussionFixture } from '../../__tests__/discussionFixtures';
import { fileFixture, ok, reviewFixture } from '../../__tests__/fixtures';
import { ReviewChatActionsContext, type ReviewChatActions } from '../../hooks/useReviewChatActions';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ownCommentFixture, renderLinked, linkedFixture, linkedReviewFixture } from '../forge/__tests__/forgeFixtures';
import { ReviewFooter, type ReviewFooterProps } from '../ReviewFooter';

const chat = (over: Partial<ReviewChatActions> = {}): ReviewChatActions => ({
  sendToChat: vi.fn().mockResolvedValue(undefined),
  reviewWithAi: vi.fn(),
  askChat: vi.fn(),
  busy: false,
  ...over,
});

const FILES = [fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs'), fileFixture('c.rs', { viewed: 'changedSince' })];

function props(over: Partial<ReviewFooterProps> = {}): ReviewFooterProps {
  return {
    review: reviewFixture(),
    files: FILES,
    zoom: 'strip',
    onZoom: vi.fn(),
    codePx: 12.5,
    onCodeSize: vi.fn(),
    ...over,
  };
}

function footer(over: Partial<ReviewFooterProps> = {}, actions: ReviewChatActions | null = chat()) {
  const shown = props(over);
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <ReviewChatActionsContext.Provider value={actions}>
        <ReviewFooter {...shown} />
      </ReviewChatActionsContext.Provider>
    </TooltipProvider>,
    { gitReviewDiscussions: vi.fn().mockResolvedValue(ok([])) },
  );
  return { ...view, shown, user: userEvent.setup() };
}

beforeEach(() => {
  useReviewViewStore.setState(useReviewViewStore.getInitialState(), true);
});

describe('the progress line', () => {
  it('says how many files are viewed, with a progress bar that says it too', () => {
    footer();
    expect(screen.getByLabelText('Review progress').textContent).toContain('1 of 3 viewed');
    const bar = screen.getByRole('progressbar', { name: 'Files viewed' });
    expect(bar).toHaveAttribute('aria-valuenow', '1');
    expect(bar).toHaveAttribute('aria-valuemax', '3');
    expect(bar).toHaveAttribute('aria-valuetext', '1 of 3 viewed');
  });

  it('says how many were changed since they were viewed', () => {
    footer();
    expect(screen.getByText(/1 changed since viewed/)).toBeInTheDocument();
  });

  it('says so when everything is viewed', () => {
    footer({ files: [fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs', { viewed: 'yes' })] });
    expect(screen.getByText('All 2 files viewed')).toBeInTheDocument();
  });
});

describe('finishing a review of local changes', () => {
  it('offers to send the comments waiting to the chat, and does', async () => {
    const actions = chat();
    const { user } = footer({ review: reviewFixture({ unsentComments: 3 }) }, actions);
    expect(screen.getByText('3 comments waiting')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Send 3 comments to chat' }));
    expect(actions.sendToChat).toHaveBeenCalledWith('unsent');
  });

  it('offers nothing when no comment waits, and waits for a text that is being composed', () => {
    footer();
    expect(screen.queryByRole('button', { name: /to chat/ })).not.toBeInTheDocument();
    expect(screen.queryByText(/waiting/)).not.toBeInTheDocument();
  });

  it('disables the button while a text is being composed', () => {
    footer({ review: reviewFixture({ unsentComments: 1 }) }, chat({ busy: true }));
    expect(screen.getByRole('button', { name: 'Send 1 comment to chat' })).toBeDisabled();
  });

  it('has nowhere to send them outside a page with a chat', () => {
    footer({ review: reviewFixture({ unsentComments: 2 }) }, null);
    expect(screen.queryByRole('button', { name: /to chat/ })).not.toBeInTheDocument();
  });
});

describe('the zoom and the code size', () => {
  it('are in the line, and report what is chosen', async () => {
    const { shown, user } = footer();
    await user.click(screen.getByRole('button', { name: 'Map' }));
    await user.click(screen.getByRole('button', { name: 'Larger code' }));
    expect(shown.onZoom).toHaveBeenCalledWith('map');
    expect(shown.onCodeSize).toHaveBeenCalledWith(1);
  });
});

describe('finishing a review of a change request', () => {
  it('counts the comments gathered for the host and has the Submit review button, which only a linked review has', async () => {
    const gathered = discussionFixture({ id: 'd1', comments: [ownCommentFixture({ id: 'c1', publishState: 'pending' })] });
    renderLinked(<ReviewFooter {...props({ review: linkedReviewFixture() })} />, {
      linked: linkedFixture(),
      api: { gitReviewDiscussions: vi.fn().mockResolvedValue(ok([gathered])) },
    });
    expect(await screen.findByText('1 comment waiting')).toBeInTheDocument();
    expect(await screen.findByRole('button', { name: 'Submit review (1)' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /to chat/ })).not.toBeInTheDocument();
  });
});
