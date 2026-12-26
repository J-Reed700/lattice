import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { setUiError } from '@/features/chat/controller/conversationActionHelpers';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { ConversationSnapshotProvider, useConversationsStore, useThreadStartsAfter } from '@/shared/conversations/conversationsStore';

import { TangentPanel } from './TangentPanel';

const h = vi.hoisted(() => ({
  base: {} as Record<string, any>,
  chatProps: null as null | Record<string, any>,
  fetchMessages: vi.fn(),
  fetchConversationDetail: vi.fn(),
  fetchBookmarks: vi.fn(),
  promote: vi.fn(),
  toast: { success: vi.fn(), error: vi.fn() },
}));

vi.mock('@/features/chat/api/conversationQueryData', () => ({
  fetchMessages: h.fetchMessages,
  fetchConversationDetail: h.fetchConversationDetail,
  fetchBookmarks: h.fetchBookmarks,
}));
vi.mock('@/features/chat/hooks/useConversationTangents', () => ({ usePromoteTangentMutation: () => ({ mutateAsync: h.promote }) }));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));

const NO_MESSAGES: Array<{ id: string; content: string }> = [];

// Stands in for the shared chat: it shows whatever conversation the panel scopes
// it to and, while that is empty, what its host asked it to say, or the library's
// questions when the host asked for none.
function Chat(props: Record<string, any>) {
  h.chatProps = props;
  const id = useConversationsStore((state) => state.activeConversationId);
  const thread = useConversationsStore((state) => state.conversations.find((conversation) => conversation.id === id)?.messages ?? NO_MESSAGES);
  const hosted = Boolean(props.starters || props.startersNote);
  return (
    <section aria-label="Shared chat" data-conversation={id}>
      {thread.map((item) => <p key={item.id}>{item.content}</p>)}
      {thread.length === 0 && !hosted && <p>The library’s suggested questions</p>}
      {thread.length === 0 && props.startersNote && <p>{props.startersNote}</p>}
      {thread.length === 0 && props.starters?.map((starter: string) => <button key={starter} type="button">{starter}</button>)}
    </section>
  );
}

// A chat that says where it was told its thread begins.
function FollowingChat() {
  return <p data-follows={useThreadStartsAfter() ?? 'nothing'}>Chat inside</p>;
}

const tangent = {
  conversationId: 't1',
  parentConversationId: 'p1',
  sourceConversationId: 'p1',
  sourceMessageId: 'm2',
  selectedText: 'The Hanseatic League controlled Baltic trade.',
  title: 'Hansa',
  createdAt: '',
  updatedAt: '',
  contextMessageCount: 2,
} as never;

const message = (id: string, role: 'user' | 'assistant', content: string) => ({ id, conversationId: 't1', role, content, createdAt: '2026-01-01T00:00:00Z' });
const context = [message('c1', 'user', 'Tell me about medieval trade'), message('c2', 'assistant', 'Trade routes grew…')];

let queryClient: QueryClient;
const panel = (onDeleted: () => void) => <TangentPanel tangent={tangent} chat={Chat} onDeleted={onDeleted} />;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={queryClient}>
    <TooltipProvider>
      <ConversationSnapshotProvider value={h.base as never}>{children}</ConversationSnapshotProvider>
    </TooltipProvider>
  </QueryClientProvider>
);
const renderPanel = () => {
  const onDeleted = vi.fn();
  const view = render(panel(onDeleted), { wrapper });
  return { ...view, onDeleted };
};

const ready = () => screen.findByRole('region', { name: 'Shared chat' });

describe('TangentPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    h.chatProps = null;
    h.base = {
      inFlightGenerations: new Map(),
      optimisticMessages: new Map(),
      cancelGeneration: vi.fn(),
      regenerateResponse: vi.fn().mockResolvedValue('answered'),
      deleteConversation: vi.fn().mockResolvedValue(true),
      selectConversation: vi.fn(),
    };
    h.fetchMessages.mockResolvedValue(context);
    h.fetchConversationDetail.mockResolvedValue({ id: 't1', title: 'Hansa' });
    h.fetchBookmarks.mockResolvedValue([]);
    h.promote.mockResolvedValue({ id: 'c-copy', title: 'Hansa' });
    conversationUiStore.setState({ optimisticMessages: new Map(), error: null, scopedErrors: new Map() } as never);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  describe('the chat', () => {
    it('shows the passage, then the shared chat on the tangent’s own thread', async () => {
      h.fetchMessages.mockResolvedValue([...context, message('m3', 'user', 'Which cities joined?'), message('m4', 'assistant', 'Lübeck led it.')]);
      renderPanel();
      expect(screen.getByText('The Hanseatic League controlled Baltic trade.')).toBeInTheDocument();
      expect(screen.getByRole('status')).toHaveTextContent('Opening tangent…');
      const chat = await ready();
      expect(chat).toHaveAttribute('data-conversation', 't1');
      expect(screen.getByText('Lübeck led it.')).toBeInTheDocument();
      expect(screen.getByText('Which cities joined?')).toBeInTheDocument();
      expect(screen.queryByText('Tell me about medieval trade')).not.toBeInTheDocument();
    });

    it('asks to be embedded and to open on its composer', async () => {
      renderPanel();
      await ready();
      expect(h.chatProps).toMatchObject({ embedded: true, autoFocus: true });
    });

    it('has its thread follow the last message the tangent inherited, where a branch before the first question forks', async () => {
      render(<TangentPanel tangent={tangent} chat={FollowingChat} onDeleted={vi.fn()} />, { wrapper });
      expect(await screen.findByText('Chat inside')).toHaveAttribute('data-follows', 'c2');
    });

    it('invites a question about the passage in an empty tangent, with a line of its own and no suggested questions', async () => {
      renderPanel();
      await ready();
      expect(h.chatProps).toMatchObject({ startersNote: 'Ask about this passage. You can return to the main conversation whenever you’re ready.' });
      expect(h.chatProps!.starters).toBeUndefined();
      expect(screen.getByText('Ask about this passage. You can return to the main conversation whenever you’re ready.')).toBeInTheDocument();
      expect(screen.queryByText('The library’s suggested questions')).not.toBeInTheDocument();
    });

    it('offers a retry when the tangent cannot be opened, with no chat to type into', async () => {
      h.fetchMessages.mockRejectedValueOnce(new Error('db locked'));
      renderPanel();
      expect(await screen.findByRole('alert')).toHaveTextContent('Couldn’t open this tangent.');
      expect(screen.queryByRole('region', { name: 'Shared chat' })).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
      await ready();
      expect(h.fetchMessages).toHaveBeenCalledTimes(2);
    });

    it('refreshes its parent’s tangents when a turn ends', async () => {
      h.base.inFlightGenerations = new Map([['t1', 'r1']]);
      const view = renderPanel();
      await ready();
      vi.spyOn(queryClient, 'invalidateQueries');
      expect(queryClient.invalidateQueries).not.toHaveBeenCalled();
      h.base = { ...h.base, inFlightGenerations: new Map() };
      view.rerender(panel(vi.fn()));
      await waitFor(() => expect(queryClient.invalidateQueries).toHaveBeenCalledWith({ queryKey: conversationKeys.tangents('p1') }));
    });
  });

  describe('a tangent on code', () => {
    const codeTangent = {
      ...(tangent as object),
      sourceMessageId: null,
      selectedText: 'fn main() {\n    run();\n}\n',
      title: 'app.rs · lines 40–42',
      contextMessageCount: 1,
      code: {
        root: '/work/app',
        path: 'src/app.rs',
        startLine: 40,
        lineCount: 3,
        revision: null,
        excerpt: 'fn main() {\n    run();\n}\n',
        surface: 'explorer',
        reviewId: null,
      },
    } as never;

    it('quotes the lines with the file, where in it they are and their numbers, not a passage', async () => {
      render(<TangentPanel tangent={codeTangent} chat={Chat} onDeleted={vi.fn()} />, { wrapper });
      await ready();

      expect(screen.getByText('src/app.rs')).toBeInTheDocument();
      expect(screen.getByText(/lines 40–42/)).toBeInTheDocument();
      expect(document.querySelector('.cm-content')).toHaveTextContent('fn main() {');
      expect([...document.querySelectorAll('.cm-lineNumbers .cm-gutterElement:not([style*="visibility"])')].map((element) => element.textContent).filter(Boolean)).toEqual(['40', '41', '42']);
      expect(document.querySelector('blockquote')).toBeNull();
    });

    it('names the commit the lines are from', async () => {
      const atCommit = { ...(codeTangent as object), code: { ...(codeTangent as { code: object }).code, revision: '3fa9c1d0e7b2' } } as never;
      render(<TangentPanel tangent={atCommit} chat={Chat} onDeleted={vi.fn()} />, { wrapper });
      await ready();

      expect(screen.getByText(/commit 3fa9c1d/)).toBeInTheDocument();
    });

    it('invites a question about the lines, not about a passage', async () => {
      render(<TangentPanel tangent={codeTangent} chat={Chat} onDeleted={vi.fn()} />, { wrapper });
      await ready();

      expect(h.chatProps).toMatchObject({ startersNote: 'Ask about these lines. You can return to the code whenever you’re ready.' });
    });

    it('is still the tangent of its thread: it starts after the lines it opened with, and copies to a conversation without closing', async () => {
      h.fetchMessages.mockResolvedValue([message('c1', 'assistant', 'The lines, quoted')]);
      const onDeleted = vi.fn();
      render(<TangentPanel tangent={codeTangent} chat={Chat} onDeleted={onDeleted} />, { wrapper });
      await ready();
      expect(screen.queryByText('The lines, quoted')).not.toBeInTheDocument();

      await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Copy to new conversation/ })); });

      expect(h.promote).toHaveBeenCalledWith(codeTangent);
      expect(onDeleted).not.toHaveBeenCalled();
    });
  });

  describe('finishing', () => {
    it('copies the tangent to a new conversation while keeping the tangent open and in the list', async () => {
      queryClient.setQueryData(conversationKeys.tangents('p1'), [{ conversationId: 't1' }, { conversationId: 't2' }]);
      const { onDeleted } = renderPanel();
      await ready();
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Copy to new conversation/ })); });
      expect(h.promote).toHaveBeenCalledWith(tangent);
      expect(onDeleted).not.toHaveBeenCalled();
      expect(queryClient.getQueryData(conversationKeys.tangents('p1'))).toEqual([{ conversationId: 't1' }, { conversationId: 't2' }]);
      const [messageText, options] = h.toast.success.mock.calls[0];
      expect(messageText).toBe('Copied tangent to a new conversation');
      options.action.onClick();
      expect(h.base.selectConversation).toHaveBeenCalledWith('c-copy');
    });

    it('reports a promotion that failed', async () => {
      h.promote.mockRejectedValueOnce(new Error('title taken'));
      const { onDeleted } = renderPanel();
      await ready();
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: /Copy to new conversation/ })); });
      expect(h.toast.error).toHaveBeenCalledWith("Couldn't copy the tangent to a new conversation", { message: 'title taken' });
      expect(onDeleted).not.toHaveBeenCalled();
    });

    it('deletes only after confirmation in the themed dialog', async () => {
      const nativeConfirm = vi.spyOn(window, 'confirm');
      const { onDeleted } = renderPanel();
      await ready();

      fireEvent.click(screen.getByRole('button', { name: 'Delete tangent' }));
      expect(nativeConfirm).not.toHaveBeenCalled();
      expect(h.base.deleteConversation).not.toHaveBeenCalled();

      const dialog = screen.getByRole('dialog');
      expect(within(dialog).getByText('Delete tangent?')).toBeInTheDocument();
      expect(within(dialog).getByText(/Delete this tangent and its messages\?/)).toBeInTheDocument();

      fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
      expect(h.base.deleteConversation).not.toHaveBeenCalled();

      fireEvent.click(screen.getByRole('button', { name: 'Delete tangent' }));
      const reopen = screen.getByRole('dialog');
      await act(async () => {
        fireEvent.click(within(reopen).getByRole('button', { name: /^Delete/ }));
      });
      expect(nativeConfirm).not.toHaveBeenCalled();
      expect(h.base.deleteConversation).toHaveBeenCalledWith('t1');
      expect(onDeleted).toHaveBeenCalled();
    });

    it('reports a delete the store refused, with its own reason and no other conversation’s', async () => {
      conversationUiStore.setState({ error: 'another conversation failed' } as never);
      h.base.deleteConversation.mockImplementationOnce(async () => {
        // As the controller files it: under the tangent, which is mounted.
        setUiError('conversation is locked', 't1');
        return false;
      });
      renderPanel();
      await ready();
      fireEvent.click(screen.getByRole('button', { name: 'Delete tangent' }));
      await act(async () => {
        fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: /^Delete/ }));
      });
      expect(h.toast.error).toHaveBeenCalledWith("Couldn't delete the tangent", { message: 'conversation is locked' });
      conversationUiStore.setState({ scopedErrors: new Map() } as never);
      h.base.deleteConversation.mockResolvedValueOnce(false);
      fireEvent.click(screen.getByRole('button', { name: 'Delete tangent' }));
      await act(async () => {
        fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: /^Delete/ }));
      });
      expect(h.toast.error).toHaveBeenLastCalledWith("Couldn't delete the tangent", { message: 'Please try again.' });
    });

    it('does neither while a reply is being written', async () => {
      h.base.inFlightGenerations = new Map([['t1', 'r1']]);
      renderPanel();
      await ready();
      expect(screen.getByRole('button', { name: /Copy to new conversation/ })).toBeDisabled();
      expect(screen.getByRole('button', { name: 'Delete tangent' })).toBeDisabled();
    });
  });
});
