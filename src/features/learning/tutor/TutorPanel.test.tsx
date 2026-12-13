import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { ApiProvider } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { tutorChatsKey } from '@/features/learning/api/learningQueryKeys';
import type { ConversationDto, CreateTutorChatRequestDto, LearningProgramDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { ConversationSnapshotProvider, useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';
import { createTestApi } from '@/tests/apiClient';
import { lesson, ok, program, programSummary } from '@/tests/learningStudioFixtures';
import type { Conversation } from '@/types/conversation';

import { TutorPanel } from './TutorPanel';

const mocks = vi.hoisted(() => ({
  fill: vi.fn(),
  projectedActiveId: null as string | null,
}));

// Stands in for the shared chat: it shows which conversation the panel scopes it
// to, and offers the starters the panel gave it as buttons that fill the composer.
vi.mock('@/features/chat/components/ChatPanel', () => ({
  ChatPanel: ({ starters }: { starters?: string[] }) => {
    mocks.projectedActiveId = useConversationsStore((state) => state.activeConversationId);
    return (
      <div>
        The shared chat
        {starters?.map((starter) => <button key={starter} type="button" onClick={() => mocks.fill(starter)}>{starter}</button>)}
      </div>
    );
  },
}));

const centering = lesson('lesson-1', 'Centering the clay');
const pulling = lesson('lesson-2', 'Pulling up the walls');
const course: LearningProgramDto = {
  ...program('active'),
  summary: programSummary('active', { id: 'course-1', title: 'Wheel throwing' }),
  modules: [{ id: 'module-1', title: 'First pots', summary: 'Making a first bowl.', outcomes: [], lessons: [centering, pulling] }],
};

/** The backend, as far as the panel reads it. */
const api = {
  listConversationsExplorer: vi.fn(),
  createTutorChat: vi.fn(),
  getConversation: vi.fn(),
  getConversationMessages: vi.fn(),
  listMessageBookmarks: vi.fn(),
};

/** The controller's actions. */
const actions = {
  deleteConversation: vi.fn(),
  renameConversation: vi.fn().mockResolvedValue(true),
  selectConversation: vi.fn(),
  regenerateResponse: vi.fn(),
};

const controller = {
  ...actions,
  inFlightGenerations: new Map(),
  optimisticMessages: new Map(),
} as unknown as ConversationsState;

function chat(id: string, title: string, bound: Pick<Conversation, 'lessonId'> = {}): Conversation {
  return { id, title, programId: 'course-1', updatedAt: '2026-11-01T00:00:00Z', ...bound };
}

const listing = (...chats: Conversation[]) => ok({ conversations: chats as ConversationDto[] });

/** The tutor chat the backend makes, already bound to the course and lesson asked for. */
const made = (request: CreateTutorChatRequestDto) =>
  ok({ ...chat('fresh', request.title, { lessonId: request.lessonId }), programId: request.programId } as ConversationDto);

function show(props: { lesson?: typeof centering; onActiveChatChange?: (chatId: string | null) => void } = { lesson: centering }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const backend = createTestApi(api);
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={backend}>
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <ConversationSnapshotProvider value={controller}>{children}</ConversationSnapshotProvider>
        </TooltipProvider>
      </QueryClientProvider>
    </ApiProvider>
  );
  render(<TutorPanel program={course} {...props} />, { wrapper });
  return { client };
}

beforeEach(() => {
  vi.clearAllMocks();
  conversationUiStore.setState({ activeConversationId: 'chat-main-1' });
  mocks.projectedActiveId = null;
  api.listConversationsExplorer.mockResolvedValue(listing());
  api.getConversation.mockImplementation(async (id: string) => ok({ conversation: chat(id, id) as ConversationDto }));
  api.getConversationMessages.mockResolvedValue(ok({ messages: [], total: 0 }));
  api.listMessageBookmarks.mockResolvedValue(ok({ bookmarks: [] }));
  api.createTutorChat.mockImplementation(async (request: CreateTutorChatRequestDto) => made(request));
});

describe('TutorPanel', () => {
  it('lists the course’s chats and projects the active one without clobbering /chat', async () => {
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering · Nov 1'), chat('two', 'Walls · Oct 30')));
    show();

    expect(await screen.findByRole('button', { name: 'Centering · Nov 1' })).toHaveAttribute('aria-current', 'true');
    expect(screen.getByRole('button', { name: 'Walls · Oct 30' })).not.toHaveAttribute('aria-current');
    expect(await screen.findByText('The shared chat')).toBeInTheDocument();
    expect(mocks.projectedActiveId).toBe('one');
    expect(actions.selectConversation).not.toHaveBeenCalled();
    expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');
    expect(api.listConversationsExplorer).toHaveBeenCalledWith({
      spaceId: null, programId: 'course-1', query: null, savedOnly: null, bookmarkedOnly: null, pinnedOnly: null,
      hasMessageBookmarks: null, includeArchived: null, limit: null, offset: null,
    });
  });

  it('notifies onActiveChatChange when switching Tutor threads so ReaderPane resets', async () => {
    const user = userEvent.setup();
    const onActiveChatChange = vi.fn();
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering · Nov 1'), chat('two', 'Walls · Oct 30')));
    show({ lesson: centering, onActiveChatChange });
    await waitFor(() => expect(onActiveChatChange).toHaveBeenCalledWith('one'));
    await user.click(screen.getByRole('button', { name: 'Walls · Oct 30' }));
    await waitFor(() => expect(onActiveChatChange).toHaveBeenLastCalledWith('two'));
    expect(screen.getByRole('button', { name: 'Walls · Oct 30' })).toHaveAttribute('aria-current', 'true');
  });

  it('opens the most recent chat locally when /chat holds a different conversation', async () => {
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering'), chat('two', 'Walls')));
    conversationUiStore.setState({ activeConversationId: 'a-chat-from-elsewhere' });
    show();

    expect(await screen.findByText('The shared chat')).toBeInTheDocument();
    expect(mocks.projectedActiveId).toBe('one');
    expect(actions.selectConversation).not.toHaveBeenCalled();
    expect(conversationUiStore.getState().activeConversationId).toBe('a-chat-from-elsewhere');
  });

  describe('starters', () => {
    it('start an empty chat from the lesson and the reviews, not the library', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering')));
      show();

      await userEvent.click(await screen.findByRole('button', { name: 'Teach me Centering the clay' }));
      expect(mocks.fill).toHaveBeenCalledWith('Teach me Centering the clay');
      expect(screen.getByRole('button', { name: 'Quiz me on what is due' })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'What should I work on next?' })).toBeInTheDocument();
    });

    it('name the lesson a chat is tied to, not the one the workspace is on', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Walls · Nov 1', { lessonId: 'lesson-2' })));
      show();

      expect(await screen.findByRole('button', { name: 'Teach me Pulling up the walls' })).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Teach me Centering the clay' })).not.toBeInTheDocument();
    });

    it('name the course when the lesson a chat is tied to has been deleted', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Glazing · Nov 1', { lessonId: 'lesson-deleted' })));
      show();

      expect(await screen.findByRole('button', { name: 'Teach me Wheel throwing' })).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Teach me Centering the clay' })).not.toBeInTheDocument();
    });

    it('name the course when the chat is not tied to a lesson and the workspace is on none', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Wheel throwing · Nov 1')));
      show({});

      expect(await screen.findByRole('button', { name: 'Teach me Wheel throwing' })).toBeInTheDocument();
    });
  });

  describe('starting a chat', () => {
    it('makes a chat on the course, and on the lesson when asked', async () => {
      show();

      await userEvent.click(await screen.findByRole('button', { name: 'Start a tutor chat' }));
      await waitFor(() => expect(api.createTutorChat).toHaveBeenCalledWith({
        programId: 'course-1', lessonId: null, title: expect.stringMatching(/^Wheel throwing · /),
      }));
      expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');

      await userEvent.click(screen.getByRole('button', { name: 'Start on Centering the clay' }));
      await waitFor(() => expect(api.createTutorChat).toHaveBeenLastCalledWith({
        programId: 'course-1', lessonId: 'lesson-1', title: expect.stringMatching(/^Centering the clay · /),
      }));
      expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-1');
    });

    it('caches the course and lesson the new chat was made on at once', async () => {
      const { client } = show();

      await userEvent.click(await screen.findByRole('button', { name: 'Start a tutor chat' }));

      await waitFor(() => expect(client.getQueryData<Conversation>(conversationKeys.detail('fresh'))).toMatchObject({
        id: 'fresh', programId: 'course-1', lessonId: null,
      }));
      expect(client.getQueryData(conversationKeys.messages('fresh'))).toEqual([]);
    });

    it('leaves the chat /chat has open alone, even when /chat opens another while the tutor chat is made', async () => {
      let answer!: () => void;
      api.createTutorChat.mockImplementation((request: CreateTutorChatRequestDto) => new Promise((resolve) => {
        answer = () => resolve(made(request));
      }));
      const { client } = show();

      await userEvent.click(await screen.findByRole('button', { name: 'Start a tutor chat' }));
      await waitFor(() => expect(api.createTutorChat).toHaveBeenCalledTimes(1));
      conversationUiStore.setState({ activeConversationId: 'chat-main-2' });
      answer();

      await waitFor(() => expect(client.getQueryData(conversationKeys.detail('fresh'))).toBeDefined());
      expect(conversationUiStore.getState().activeConversationId).toBe('chat-main-2');
    });

    it('makes the sidebar’s new chat on the lesson the workspace is on', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering · Nov 1')));
      show();

      await userEvent.click(await screen.findByRole('button', { name: 'New tutor chat' }));
      await waitFor(() => expect(api.createTutorChat).toHaveBeenCalledWith({
        programId: 'course-1', lessonId: 'lesson-1', title: expect.stringMatching(/^Centering the clay · /),
      }));
      expect(actions.deleteConversation).not.toHaveBeenCalled();
    });

    it('offers a course-wide chat beside the lesson’s, and makes it on the course alone', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering · Nov 1')));
      show();

      await userEvent.click(await screen.findByRole('button', { name: 'Start a course-wide tutor chat' }));

      await waitFor(() => expect(api.createTutorChat).toHaveBeenCalledWith({
        programId: 'course-1', lessonId: null, title: expect.stringMatching(/^Wheel throwing · /),
      }));
    });

    it('offers no separate course-wide chat while the workspace is on no lesson', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Wheel throwing · Nov 1')));
      show({});

      await screen.findByRole('button', { name: 'Wheel throwing · Nov 1' });
      expect(screen.getByRole('button', { name: 'New tutor chat' })).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Start a course-wide tutor chat' })).not.toBeInTheDocument();
    });

    it('offers no separate course-wide chat before the course has one', async () => {
      show();

      await screen.findByRole('button', { name: 'Start a tutor chat' });
      expect(screen.getByRole('button', { name: 'New tutor chat' })).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Start a course-wide tutor chat' })).not.toBeInTheDocument();
    });

    it('says why a chat could not be started, and lists no chat for it', async () => {
      api.createTutorChat.mockResolvedValue({ ok: false, error: 'Accept the course first' });
      const { client } = show();

      await userEvent.click(await screen.findByRole('button', { name: 'Start a tutor chat' }));

      expect(await screen.findByRole('alert')).toHaveTextContent('Accept the course first');
      await waitFor(() => expect(client.getQueryData(tutorChatsKey('course-1'))).toEqual([]));
      expect(client.getQueryData(conversationKeys.detail('fresh'))).toBeUndefined();
      expect(actions.deleteConversation).not.toHaveBeenCalled();
    });

    it('keeps a made chat when a later step fails', async () => {
      const { client } = show();
      vi.spyOn(client, 'invalidateQueries').mockRejectedValue(new Error('refresh failed'));

      await userEvent.click(await screen.findByRole('button', { name: 'Start a tutor chat' }));

      expect(await screen.findByRole('alert')).toHaveTextContent('refresh failed');
      expect(api.createTutorChat).toHaveBeenCalledTimes(1);
      expect(client.getQueryData<Conversation[]>(tutorChatsKey('course-1'))).toMatchObject([{ id: 'fresh' }]);
      expect(actions.deleteConversation).not.toHaveBeenCalled();
    });

    it('shows why a start failed over the open chat, until another chat is picked', async () => {
      api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering'), chat('two', 'Walls')));
      const { client } = show();
      vi.spyOn(client, 'invalidateQueries').mockRejectedValue(new Error('refresh failed'));

      await userEvent.click(await screen.findByRole('button', { name: 'New tutor chat' }));

      expect(await screen.findByRole('alert')).toHaveTextContent('refresh failed');
      await userEvent.click(screen.getByRole('button', { name: 'Walls' }));
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    });
  });

  it('asks before a chat is deleted', async () => {
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering')));
    actions.deleteConversation.mockResolvedValue(true);
    show();

    await userEvent.click(await screen.findByRole('button', { name: 'Delete Centering' }));
    await userEvent.click(screen.getByRole('button', { name: 'Delete conversation' }));

    await waitFor(() => expect(actions.deleteConversation).toHaveBeenCalledWith('one'));
  });

  it('renames a tutor chat from the sidebar list and from the chat header', async () => {
    const user = userEvent.setup();
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering'), chat('two', 'Walls')));
    actions.renameConversation.mockResolvedValue(true);
    show();

    await user.click(await screen.findByRole('button', { name: 'Rename Walls' }));
    const rowInput = screen.getByRole('textbox', { name: 'Rename conversation: Walls' });
    await user.clear(rowInput);
    await user.type(rowInput, 'Thin walls{Enter}');
    expect(actions.renameConversation).toHaveBeenCalledWith('two', 'Thin walls');

    await user.click(screen.getByRole('button', { name: 'Rename tutor chat' }));
    const headerInput = screen.getByRole('textbox', { name: 'Rename conversation: Centering' });
    await user.clear(headerInput);
    await user.type(headerInput, 'Clay wedging{Enter}');
    expect(actions.renameConversation).toHaveBeenCalledWith('one', 'Clay wedging');
  });

  it('cycles the tutor chat through compact, half, wide, and back to compact', async () => {
    const user = userEvent.setup();
    api.listConversationsExplorer.mockResolvedValue(listing(chat('one', 'Centering')));
    show();

    const sidebar = await screen.findByRole('complementary', { name: 'Tutor chats' });
    const container = sidebar.parentElement as HTMLElement;
    expect(container).toHaveAttribute('data-expand-stage', 'compact');
    expect(container).not.toHaveAttribute('data-expanded');
    expect(sidebar).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat halfway' })).not.toHaveAttribute('aria-pressed');

    // Click 1: compact -> half (hides sidebar, keeps framed card container).
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(container).toHaveAttribute('data-expand-stage', 'half');
    expect(container).toHaveAttribute('data-expanded', 'true');
    expect(sidebar).toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat to widescreen' })).toHaveAttribute('aria-pressed', 'true');

    // Click 2: half -> wide (full widescreen layout).
    await user.click(screen.getByRole('button', { name: 'Expand chat to widescreen' }));
    expect(container).toHaveAttribute('data-expand-stage', 'wide');
    expect(container).toHaveAttribute('data-expanded', 'true');
    expect(sidebar).toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Collapse chat' })).toHaveAttribute('aria-pressed', 'true');

    // Click 3: wide -> compact (restores sidebar and compact state).
    await user.click(screen.getByRole('button', { name: 'Collapse chat' }));
    expect(container).toHaveAttribute('data-expand-stage', 'compact');
    expect(container).not.toHaveAttribute('data-expanded');
    expect(sidebar).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat halfway' })).not.toHaveAttribute('aria-pressed');
  });
});
