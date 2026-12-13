import type { ReactNode } from 'react';

import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';

import '@/tests/interactionDom';

import { ReviewChat } from '../ReviewChat';

import type { ReviewThreads } from '../../hooks/useReviewThread';

vi.mock('@/features/chat/components/tangents/TangentConversation', () => ({
  ScopedConversationProvider: ({ conversationId, children }: { conversationId: string; children: ReactNode }) => (
    <div data-testid="scoped-conversation" data-conversation-id={conversationId}>
      {children}
    </div>
  ),
}));
vi.mock('@/features/chat/components/ChatPanel', () => ({
  ChatPanel: ({ composerNotice, composerChips }: { composerNotice?: ReactNode; composerChips?: ReactNode }) => (
    <div>
      Conversation messages
      <div data-testid="composer-notice">{composerNotice}</div>
      <div data-testid="composer-chips">{composerChips}</div>
      <textarea aria-label="Message composer" />
    </div>
  ),
}));
vi.mock('../ReviewChatDrafts', () => ({ ReviewChatDrafts: ({ conversationId }: { conversationId: string }) => <p>Drafts of {conversationId}</p> }));
vi.mock('../ReviewChatPass', () => ({ ReviewChatPass: ({ reviewId }: { reviewId: string }) => <p>Pass of {reviewId}</p> }));
vi.mock('../ReviewSelectionChip', () => ({ ReviewSelectionChip: () => <span>Selected lines chip</span> }));

const thread = (id: string, title: string, updatedAt = '2026-12-10T12:00:00Z') => ({ id, title, updatedAt });

function threadsOf(overrides: Partial<ReviewThreads> = {}): ReviewThreads {
  return {
    threads: [thread('t1', 'Fix the parser · Dec 10'), thread('t2', 'Second look · Dec 11', '2026-12-11T12:00:00Z')],
    activeId: 't1',
    preparing: false,
    error: null,
    select: vi.fn(),
    create: vi.fn().mockResolvedValue('t3'),
    rename: vi.fn().mockResolvedValue(true),
    remove: vi.fn().mockResolvedValue(true),
    retry: vi.fn(),
    ensureActive: vi.fn(),
    ...overrides,
  };
}

function show(threads: ReviewThreads, focusRequest = 0) {
  return render(
    <TooltipProvider delayDuration={0}>
      <ReviewChat reviewId="r1" threads={threads} focusRequest={focusRequest} />
    </TooltipProvider>,
  );
}

describe('the chat column', () => {
  it('shows the active thread in the ordinary chat, with the pass and drafts lines and the selection chip in the composer', () => {
    show(threadsOf());
    expect(screen.getByTestId('scoped-conversation')).toHaveAttribute('data-conversation-id', 't1');
    expect(screen.getByTestId('composer-notice')).toHaveTextContent('Pass of r1');
    expect(screen.getByTestId('composer-notice')).toHaveTextContent('Drafts of t1');
    expect(screen.getByTestId('composer-chips')).toHaveTextContent('Selected lines chip');
    expect(screen.getByRole('button', { name: /Fix the parser · Dec 10/ })).toBeInTheDocument();
  });

  it('lists the review\'s threads and switches to the one picked', async () => {
    const user = userEvent.setup();
    const threads = threadsOf();
    show(threads);
    await user.click(screen.getByRole('button', { name: /Fix the parser · Dec 10/ }));
    expect(screen.getByText('Threads in this review', { selector: 'p' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /Second look/ }));
    expect(threads.select).toHaveBeenCalledWith('t2');
  });

  it('counts the threads once there is more than one', () => {
    show(threadsOf());
    expect(screen.getByRole('button', { name: /Fix the parser · Dec 10/ })).toHaveTextContent('2');
  });

  it('starts a new thread', async () => {
    const user = userEvent.setup();
    const threads = threadsOf();
    show(threads);
    await user.click(screen.getByRole('button', { name: 'New thread' }));
    expect(threads.create).toHaveBeenCalledTimes(1);
  });

  it('cannot start another thread while one is being made', () => {
    show(threadsOf({ preparing: true }));
    expect(screen.getByRole('button', { name: 'New thread' })).toBeDisabled();
  });

  it('renames the active thread from the actions menu and any thread from the switcher', async () => {
    const user = userEvent.setup();
    const threads = threadsOf();
    show(threads);

    await user.click(screen.getByRole('button', { name: 'Conversation actions' }));
    await user.click(screen.getByRole('button', { name: 'Rename' }));
    const activeInput = screen.getByRole('textbox', { name: 'Rename conversation: Fix the parser · Dec 10' });
    await user.clear(activeInput);
    await user.type(activeInput, 'Parser edge cases{Enter}');
    expect(threads.rename).toHaveBeenCalledWith('t1', 'Parser edge cases');

    await user.click(screen.getByRole('button', { name: /Fix the parser · Dec 10/ }));
    await user.click(screen.getAllByRole('button', { name: 'Rename thread' })[1]);
    const rowInput = screen.getByRole('textbox', { name: 'Rename conversation: Second look · Dec 11' });
    await user.clear(rowInput);
    await user.type(rowInput, 'Follow-up review{Enter}');
    expect(threads.rename).toHaveBeenCalledWith('t2', 'Follow-up review');
  });

  it('deletes the active conversation after confirmation', async () => {
    const user = userEvent.setup();
    const threads = threadsOf();
    show(threads);
    await user.click(screen.getByRole('button', { name: 'Conversation actions' }));
    await user.click(screen.getByRole('button', { name: 'Delete conversation…' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('Fix the parser · Dec 10');
    expect(threads.remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Delete conversation' }));
    expect(threads.remove).toHaveBeenCalledWith('t1');
  });
});

describe('while there is no thread to show', () => {
  it('says the thread is opening', () => {
    show(threadsOf({ threads: [], activeId: null, preparing: true }));
    expect(screen.getByText('Opening this review’s thread…')).toBeInTheDocument();
    expect(screen.queryByTestId('scoped-conversation')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Opening thread…/ })).toBeDisabled();
  });

  it('says what went wrong and offers to try again', async () => {
    const user = userEvent.setup();
    const threads = threadsOf({ threads: [], activeId: null, error: 'That review is gone.' });
    show(threads);
    expect(screen.getByRole('alert')).toHaveTextContent('That review is gone.');
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(threads.retry).toHaveBeenCalledTimes(1);
  });
});

describe('taking the cursor', () => {
  it('goes to the composer when the page asks', () => {
    const threads = threadsOf();
    const { rerender } = show(threads, 0);
    expect(document.activeElement).not.toBe(screen.getByRole('textbox', { name: 'Message composer' }));
    rerender(
      <TooltipProvider delayDuration={0}>
        <ReviewChat reviewId="r1" threads={threads} focusRequest={1} />
      </TooltipProvider>,
    );
    expect(document.activeElement).toBe(screen.getByRole('textbox', { name: 'Message composer' }));
  });
});
