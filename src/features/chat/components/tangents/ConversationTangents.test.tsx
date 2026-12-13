import { useContext } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { deferred } from '@/tests/deferred';

import { ConversationTangents } from './ConversationTangents';
import { TangentSelectionContext } from './TangentSelection';

const h = vi.hoisted(() => ({
  api: {
    listConversationTangents: vi.fn(),
    createConversationTangent: vi.fn(),
    promoteConversationTangent: vi.fn(),
    renameConversation: vi.fn(),
  },
  panelProps: null as null | Record<string, any>,
  toast: { error: vi.fn(), success: vi.fn(), warning: vi.fn() },
}));

vi.mock('@/lib/api', () => ({ VaultAPI: h.api, default: h.api }));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));
vi.mock('@/features/reading/components/CitationVisibilityToggle', () => ({ CitationVisibilityToggle: () => null }));
vi.mock('./TangentPanel', () => ({
  TangentPanel: (props: Record<string, any>) => {
    h.panelProps = props;
    return <button type="button" onClick={props.onPromoted}>Promote {props.tangent.title}</button>;
  },
}));

const Chat = () => <p>Shared chat</p>;

const tangent = (id: string, title: string) => ({
  conversationId: id, parentConversationId: 'p1', sourceConversationId: 'p1', sourceMessageId: 'm1',
  selectedText: `${title} passage`, title, createdAt: '', updatedAt: '', contextMessageCount: 2,
});

function AskInTangent() {
  const tangents = useContext(TangentSelectionContext);
  return (
    <button type="button" disabled={tangents?.creating} onClick={() => tangents?.create({ conversationId: 'p1', messageId: 'm1', selectedText: 'Spice routes' })}>
      Ask in a tangent
    </button>
  );
}

let queryClient: QueryClient;
const renderTangents = (conversationTitle?: string) => render(
  <QueryClientProvider client={queryClient}>
    <TooltipProvider>
      <ConversationTangents conversationId="p1" conversationTitle={conversationTitle} chat={Chat}>
        <AskInTangent />
      </ConversationTangents>
    </TooltipProvider>
  </QueryClientProvider>,
);

const toggle = () => screen.getByRole('button', { name: /^Tangents/ });

describe('ConversationTangents', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    h.panelProps = null;
    h.api.listConversationTangents.mockResolvedValue({ ok: true, data: [tangent('t1', 'Silk Road'), tangent('t2', 'Amber Road')] });
    h.api.renameConversation.mockResolvedValue({ ok: true, data: null });
    conversationUiStore.setState({ requestedTangent: null } as never);
  });

  it('counts tangents on the toggle and lists them when opened', async () => {
    renderTangents();
    await waitFor(() => expect(toggle()).toHaveTextContent('Tangents · 2'));
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle());
    const panel = screen.getByRole('complementary', { name: 'Tangents' });
    expect(panel).toBeInTheDocument();
    expect(screen.getByText('Silk Road passage')).toBeInTheDocument();
  });

  it('lists a tangent on code by the lines it quotes, beside the tangents of replies', async () => {
    h.api.listConversationTangents.mockResolvedValue({
      ok: true,
      data: [
        tangent('t1', 'Silk Road'),
        {
          ...tangent('t3', 'app.rs · lines 4–5'),
          sourceMessageId: null,
          selectedText: 'fn main() {\n    run();\n}\n',
          code: { root: '/work/app', path: 'src/app.rs', startLine: 4, lineCount: 3, revision: null, excerpt: 'fn main() {\n    run();\n}\n', surface: 'explorer', reviewId: null },
        },
      ],
    });
    renderTangents();
    await waitFor(() => expect(toggle()).toHaveTextContent('Tangents · 2'));

    fireEvent.click(toggle());

    expect(screen.getByRole('button', { name: /app\.rs · lines 4–5/ })).toHaveTextContent('fn main() {');
    expect(screen.getByText('Silk Road passage')).toBeInTheDocument();
  });

  it('opens a tangent and goes back to the list', async () => {
    renderTangents();
    fireEvent.click(toggle());
    fireEvent.click(await screen.findByRole('button', { name: /Amber Road/ }));
    expect(screen.getByRole('heading', { name: 'Amber Road' })).toBeInTheDocument();
    expect(h.panelProps).toMatchObject({ chat: Chat });
    fireEvent.click(screen.getByRole('button', { name: 'All tangents' }));
    expect(screen.getByRole('heading', { name: 'Tangents' })).toBeInTheDocument();
  });

  it('renames the open conversation from the top bar, an open tangent from its header, and a tangent from the list', async () => {
    renderTangents('Trade routes');
    fireEvent.click(screen.getByRole('button', { name: 'Rename conversation' }));
    const convInput = screen.getByRole('textbox', { name: 'Rename conversation: Trade routes' });
    fireEvent.change(convInput, { target: { value: 'Ancient trade' } });
    fireEvent.keyDown(convInput, { key: 'Enter' });
    await waitFor(() => expect(h.api.renameConversation).toHaveBeenCalledWith('p1', 'Ancient trade'));

    fireEvent.click(toggle());
    fireEvent.click((await screen.findAllByRole('button', { name: 'Rename tangent' }))[0]);
    const listInput = screen.getByRole('textbox', { name: 'Rename tangent: Silk Road' });
    fireEvent.change(listInput, { target: { value: 'Caravan routes' } });
    fireEvent.keyDown(listInput, { key: 'Enter' });
    await waitFor(() => expect(h.api.renameConversation).toHaveBeenCalledWith('t1', 'Caravan routes'));
    expect(await screen.findByRole('button', { name: /Caravan routes/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Amber Road/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Rename tangent' }));
    const headerInput = screen.getByRole('textbox', { name: 'Rename tangent: Amber Road' });
    // Escape cancels rename without closing the dock.
    fireEvent.keyDown(headerInput, { key: 'Escape' });
    expect(screen.getByRole('complementary', { name: 'Tangents' })).toBeInTheDocument();
    expect(screen.queryByRole('textbox')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Rename tangent' }));
    const headerInput2 = screen.getByRole('textbox', { name: 'Rename tangent: Amber Road' });
    fireEvent.change(headerInput2, { target: { value: 'Baltic amber' } });
    fireEvent.keyDown(headerInput2, { key: 'Enter' });
    await waitFor(() => expect(h.api.renameConversation).toHaveBeenCalledWith('t2', 'Baltic amber'));
    expect(await screen.findByRole('heading', { name: 'Baltic amber' })).toBeInTheDocument();
  });

  it('closes the panel after a promotion, and on Escape or the close button', async () => {
    renderTangents();
    fireEvent.click(toggle());
    fireEvent.click(await screen.findByRole('button', { name: /Silk Road/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Promote Silk Road' }));
    expect(screen.queryByRole('complementary')).not.toBeInTheDocument();
    expect(toggle()).toHaveFocus();
    fireEvent.click(toggle());
    fireEvent.keyDown(screen.getByRole('complementary'), { key: 'Escape' });
    expect(screen.queryByRole('complementary')).not.toBeInTheDocument();
    fireEvent.click(toggle());
    fireEvent.keyDown(screen.getByRole('complementary'), { key: 'a' });
    fireEvent.click(screen.getByRole('button', { name: 'Close tangents' }));
    expect(screen.queryByRole('complementary')).not.toBeInTheDocument();
    fireEvent.click(toggle());
    fireEvent.click(toggle());
    expect(screen.queryByRole('complementary')).not.toBeInTheDocument();
  });

  it('explains tangents when there are none', async () => {
    h.api.listConversationTangents.mockResolvedValueOnce({ ok: true, data: [] });
    renderTangents();
    fireEvent.click(toggle());
    expect(screen.getByRole('status')).toHaveTextContent('Loading tangents…');
    expect(await screen.findByText(/Explore an idea without losing your place/)).toBeInTheDocument();
    expect(toggle()).toHaveTextContent(/^Tangents$/);
  });

  it('offers a retry when tangents cannot load', async () => {
    h.api.listConversationTangents.mockResolvedValueOnce({ ok: false, error: 'db locked' });
    renderTangents();
    fireEvent.click(toggle());
    expect(await screen.findByRole('alert')).toHaveTextContent('Couldn’t load tangents.');
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText('Silk Road')).toBeInTheDocument();
  });

  it('opens a tangent another surface asked for', async () => {
    renderTangents();
    await waitFor(() => expect(toggle()).toHaveTextContent('Tangents · 2'));
    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'p1', tangentId: 't2' } } as never));
    expect(await screen.findByRole('button', { name: 'Promote Amber Road' })).toBeInTheDocument();
    expect(conversationUiStore.getState().requestedTangent).toBeNull();
  });

  it('ignores a request meant for another conversation', () => {
    renderTangents();
    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'other', tangentId: 't2' } } as never));
    expect(screen.queryByRole('complementary')).not.toBeInTheDocument();
  });

  describe('sizing the panel', () => {
    const edge = () => screen.getByRole('separator', { name: 'Resize tangents' });

    it('is sized by its edge, and opens at that width the next time', async () => {
      renderTangents();
      fireEvent.click(toggle());
      expect(edge()).toHaveAttribute('aria-valuenow', '420');
      fireEvent.keyDown(edge(), { key: 'ArrowLeft' });
      expect(edge()).toHaveAttribute('aria-valuenow', '444');
      fireEvent.click(await screen.findByRole('button', { name: /Silk Road/ }));
      expect(edge()).toHaveAttribute('aria-valuenow', '444');
      fireEvent.click(screen.getByRole('button', { name: 'Close tangents' }));
      fireEvent.click(toggle());
      expect(edge()).toHaveAttribute('aria-valuenow', '444');
    });

    it('expands over the conversation from the list or an open tangent, and shrinks back', async () => {
      renderTangents();
      fireEvent.click(toggle());
      const panel = screen.getByRole('complementary', { name: 'Tangents' });
      fireEvent.click(screen.getByRole('button', { name: 'Expand tangents' }));
      expect(panel).toHaveAttribute('data-expanded', 'true');
      fireEvent.click(await screen.findByRole('button', { name: /Silk Road/ }));
      expect(panel).toHaveAttribute('data-expanded', 'true');
      fireEvent.click(screen.getByRole('button', { name: 'Shrink tangents' }));
      expect(panel).not.toHaveAttribute('data-expanded');
      fireEvent.click(screen.getByRole('button', { name: 'Close tangents' }));
      fireEvent.click(toggle());
      expect(screen.getByRole('button', { name: 'Expand tangents' })).toBeInTheDocument();
    });
  });

  describe('starting a tangent', () => {
    it('creates one from a selection, lists it first and opens it', async () => {
      const created = deferred<unknown>();
      h.api.createConversationTangent.mockReturnValueOnce(created.promise);
      renderTangents();
      await waitFor(() => expect(toggle()).toHaveTextContent('Tangents · 2'));
      const ask = screen.getByRole('button', { name: 'Ask in a tangent' }) as HTMLButtonElement;
      // Two requests in the same tick: the second is ignored.
      act(() => { ask.click(); ask.click(); });
      expect(ask).toBeDisabled();
      await waitFor(() => expect(h.api.createConversationTangent).toHaveBeenCalledTimes(1));
      expect(h.api.createConversationTangent).toHaveBeenCalledWith({ conversationId: 'p1', messageId: 'm1', selectedText: 'Spice routes' });
      await act(async () => { created.resolve({ ok: true, data: tangent('t3', 'Spice routes') }); await created.promise; });
      expect(await screen.findByRole('button', { name: 'Promote Spice routes' })).toBeInTheDocument();
      expect((queryClient.getQueryData(conversationKeys.tangents('p1')) as Array<{ conversationId: string }>).map((item) => item.conversationId)).toEqual(['t3', 't1', 't2']);
    });

    it('reports a tangent that could not start', async () => {
      h.api.createConversationTangent.mockResolvedValueOnce({ ok: false, error: 'message deleted' });
      renderTangents();
      await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Ask in a tangent' })); });
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't start the tangent", { message: 'message deleted' }));
      expect(screen.getByRole('button', { name: 'Ask in a tangent' })).toBeEnabled();
    });
  });
});
