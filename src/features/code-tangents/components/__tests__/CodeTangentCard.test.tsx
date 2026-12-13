import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { conversationUiStore } from '@/features/chat';
import { conversationKeys } from '@/shared/conversations/conversationKeys';

import { codeTangentKeys } from '../../api/queries';
import { CodeTangentCard } from '../CodeTangentCard';

import type { CodeTangent } from '../../model/anchor';

const h = vi.hoisted(() => ({
  chat: null as null | Record<string, unknown>,
  scope: null as null | Record<string, unknown>,
  turnEnd: null as null | (() => void),
  renameConversation: vi.fn(),
}));

vi.mock('@/features/chat', async () => {
  const { conversationUiStore: store } = await vi.importActual<typeof import('@/features/chat/stores/conversationUiStore')>(
    '@/features/chat/stores/conversationUiStore',
  );
  return {
    conversationUiStore: store,
    useRenameConversation: () => h.renameConversation,
    // The shared chat and the conversation it is scoped to, as stand-ins that say how they were asked for.
    ChatPanel: (props: Record<string, unknown>) => {
      h.chat = props;
      return <p>The chat inside the tangent</p>;
    },
    TangentConversation: ({ children, ...scope }: { children: ReactNode; onTurnEnd: () => void }) => {
      h.scope = scope;
      h.turnEnd = scope.onTurnEnd;
      return <div data-testid="scope">{children}</div>;
    },
  };
});

const tangent: CodeTangent = {
  id: 't1',
  parentId: 'p1',
  title: 'app.rs · lines 40–42',
  updatedAt: 1,
  replies: 0,
  inherited: 1,
  anchor: {
    root: '/work/app',
    path: 'src/app.rs',
    startLine: 40,
    lineCount: 3,
    revision: null,
    excerpt: 'fn main() {\n    run();\n}\n',
    surface: 'explorer' as const,
    reviewId: null,
  },
};

let client: QueryClient;
function show(overrides: Partial<CodeTangent> = {}, props: { autoFocus?: boolean } = {}) {
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <CodeTangentCard tangent={{ ...tangent, ...overrides }} onClose={onClose} {...props} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { onClose };
}

beforeEach(() => {
  client = new QueryClient();
  h.chat = null;
  h.scope = null;
  h.renameConversation.mockReset().mockResolvedValue(true);
  conversationUiStore.setState({ requestedTangent: null });
});

describe('CodeTangentCard', () => {
  it('is named for the lines it is about, and quotes them with their numbers', () => {
    show();

    const card = screen.getByRole('region', { name: 'Tangent on lines 40–42 of src/app.rs' });
    expect(within(card).getByRole('heading', { name: 'app.rs · lines 40–42' })).toBeInTheDocument();
    expect(card.querySelector('.cm-content')).toHaveTextContent('fn main() {');
    expect([...card.querySelectorAll('.cm-lineNumbers .cm-gutterElement:not([style*="visibility"])')].map((element) => element.textContent).filter(Boolean)).toEqual(['40', '41', '42']);
  });

  it('shows the conversation, scoped to the tangent past the lines it opened with', () => {
    show({ inherited: 1 }, { autoFocus: true });

    expect(screen.getByText('The chat inside the tangent')).toBeInTheDocument();
    expect(h.scope).toMatchObject({ conversationId: 't1', inheritedCount: 1 });
    expect(h.chat).toMatchObject({ embedded: true, autoFocus: true, startersNote: 'Ask a follow-up about these lines.' });
  });

  it('names the commit when the lines are from one, and counts the answers', () => {
    show({ replies: 2, anchor: { ...tangent.anchor, revision: '3fa9c1d0e7b2' } });

    expect(screen.getByText(/commit 3fa9c1d/)).toBeInTheDocument();
    expect(screen.getByText('2 answers')).toBeInTheDocument();
  });

  it('says "1 answer" for one', () => {
    show({ replies: 1 });
    expect(screen.getByText('1 answer')).toBeInTheDocument();
  });

  it('opens in the panel of the thread it hangs from', async () => {
    show();

    await userEvent.click(screen.getByRole('button', { name: 'Open in panel' }));

    expect(conversationUiStore.getState().requestedTangent).toEqual({ parentId: 'p1', tangentId: 't1' });
  });

  it('hides the conversation and shows it again, keeping the lines', async () => {
    show();

    await userEvent.click(screen.getByRole('button', { name: 'Hide the conversation' }));
    expect(screen.queryByText('The chat inside the tangent')).not.toBeInTheDocument();
    expect(screen.getByText('lines 40–42 · conversation hidden')).toBeInTheDocument();
    expect(document.querySelector('.cm-content')).toHaveTextContent('run();');

    await userEvent.click(screen.getByRole('button', { name: 'Show the conversation' }));
    expect(screen.getByText('The chat inside the tangent')).toBeInTheDocument();
  });

  it('is put away from its close button and with Escape', async () => {
    const { onClose } = show();

    await userEvent.click(screen.getByRole('button', { name: 'Close tangent' }));
    fireEvent.keyDown(screen.getByRole('region'), { key: 'Escape' });

    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it('renames the tangent inline, and Escape cancels rename without closing the card', async () => {
    const user = userEvent.setup();
    const { onClose } = show();

    await user.click(screen.getByRole('button', { name: 'Rename tangent' }));
    const input = screen.getByRole('textbox', { name: 'Rename tangent: app.rs · lines 40–42' });
    expect(input).toHaveValue('app.rs · lines 40–42');
    await user.keyboard('{Escape}');
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.queryByRole('textbox', { name: 'Rename tangent: app.rs · lines 40–42' })).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Rename tangent' }));
    const input2 = screen.getByRole('textbox', { name: 'Rename tangent: app.rs · lines 40–42' });
    await user.clear(input2);
    await user.type(input2, 'Entry point question{Enter}');
    expect(h.renameConversation).toHaveBeenCalledWith('t1', 'Entry point question');
  });

  it('refreshes what an answer changes when a turn ends: the file\'s list and the thread\'s', () => {
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    show();

    h.turnEnd?.();

    expect(invalidate).toHaveBeenCalledWith({ queryKey: codeTangentKeys.file('/work/app', 'src/app.rs') });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: conversationKeys.tangents('p1') });
  });
});
