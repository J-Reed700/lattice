import type { Ref } from 'react';

import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { isMacOS } from '@/config/shortcuts';
import {
  chatExpandActionLabel,
  conversationUiStore,
  isChatExpanded,
  revealInReview,
  revealOnDiskInReview,
  reviewFocusFor,
  type ChatExpandStage,
} from '@/features/chat';
import { usePaletteCommandsStore } from '@/features/palette/stores/paletteCommandsStore';
import type * as Wire from '@/lib/bindings';
import { conversationDraftKey, readDraft, setDraft } from '@/shared/drafts/drafts';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { listFixture, ok, repositoryFixture, reviewFixture, ROOT, settingsFixture } from '../../__tests__/fixtures';
import { DEFAULT_CHAT_PX, useReviewViewStore } from '../../stores/reviewViewStore';
import { ReviewPage } from '../ReviewPage';

import type { AskFocus } from '../../model/chatFocus';
import type { ReviewToolbarProps } from '../ReviewToolbar';

const mocks = vi.hoisted(() => ({
  scrollToPath: vi.fn(),
  revealLines: vi.fn(),
  askChat: undefined as undefined | ((focus: AskFocus) => void),
  index: { open: vi.fn() },
  threadOptions: vi.fn(),
  threads: {
    threads: [] as unknown[],
    activeId: 'c1' as string | null,
    preparing: false,
    error: null as string | null,
    select: vi.fn(),
    create: vi.fn(),
    remove: vi.fn(),
    retry: vi.fn(),
    ensureActive: vi.fn(),
  },
  sendMessage: vi.fn(),
  chatProps: vi.fn(),
}));

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());
vi.mock('@/features/explorer', () => ({
  useExplorerFolders: () => ({ folders: [] }),
  useExplorerIndexCommands: () => mocks.index,
}));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { sendMessage: typeof mocks.sendMessage }) => unknown) => select({ sendMessage: mocks.sendMessage }),
}));
vi.mock('../../hooks/useReviewThread', () => ({
  useReviewThread: (options: unknown) => {
    mocks.threadOptions(options);
    return mocks.threads;
  },
}));
vi.mock('../ReviewChat', () => ({
  ReviewChat: (props: { reviewId: string; focusRequest: number; threads: { activeId: string | null }; expandStage?: ChatExpandStage; onCycleExpand?: () => void }) => {
    mocks.chatProps(props);
    const stage = props.expandStage ?? 'compact';
    return (
      <div data-testid="chat" data-focus-request={props.focusRequest}>
        chat of {props.reviewId}
        {props.onCycleExpand && (
          <button
            type="button"
            aria-pressed={isChatExpanded(stage) || undefined}
            data-expand-stage={stage}
            onClick={props.onCycleExpand}
          >
            {chatExpandActionLabel(stage)}
          </button>
        )}
      </div>
    );
  },
}));
vi.mock('../ReferenceColumn', () => ({
  ReferenceColumn: ({ request, onClose }: { request: { source: { kind: string; path: string }; lines: unknown }; onClose: () => void }) => (
    <section aria-label="Reference">
      {request.source.kind}: {request.source.path} {JSON.stringify(request.lines)}
      <button type="button" onClick={onClose}>Close reference</button>
    </section>
  ),
}));
vi.mock('../ColumnStrip', async () => {
  const { useImperativeHandle: imperativeHandle } = await vi.importActual<typeof import('react')>('react');
  return {
    ColumnStrip: ({ files, ref, onAskChat }: { files: Wire.FileChangeDto[]; ref?: Ref<unknown>; onAskChat?: (focus: AskFocus) => void }) => {
      imperativeHandle(ref, () => ({ handle: vi.fn(), scrollToPath: mocks.scrollToPath, revealLines: mocks.revealLines }), []);
      mocks.askChat = onAskChat;
      return <div data-testid="strip">{files.map((file) => file.path).join(', ')}</div>;
    },
  };
});
// The toolbar is the columns agent's; here it is the three things the page hands it for the chat, and the review's menu.
vi.mock('../ReviewToolbar', async () => {
  const { ReviewMenu } = await vi.importActual<typeof import('../ReviewMenu')>('../ReviewMenu');
  return {
    ReviewToolbar: ({ review, chatOpen, onToggleChat, onReviewWithAi }: ReviewToolbarProps) => (
      <header role="banner" aria-label="Review toolbar">
        <button type="button" aria-pressed={chatOpen} onClick={onToggleChat}>Chat</button>
        <button type="button" onClick={onReviewWithAi}>Review with AI</button>
        <ReviewMenu review={review} onOpen={() => {}} />
      </header>
    ),
  };
});

const mod = isMacOS() ? { metaKey: true } : { ctrlKey: true };
const press = (key: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(document.body, { key, ...init });
const initialView = useReviewViewStore.getInitialState();
const view = () => useReviewViewStore.getState();
const chatColumn = () => screen.queryByRole('region', { name: 'Chat about this review' });

type Api = Parameters<typeof renderWithApi>[1];

function renderPage(api: Api = {}, review = reviewFixture()) {
  const backend = {
    gitReviewGet: vi.fn().mockResolvedValue(ok(review)),
    gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture(['src/a.rs', 'src/b.rs']))),
    gitReviewList: vi.fn().mockResolvedValue(ok([])),
    gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture())),
    gitReviewPresets: vi.fn().mockResolvedValue(ok([])),
    gitReviewOpenRepository: vi.fn().mockResolvedValue(ok(repositoryFixture())),
    gitReviewListRefs: vi.fn().mockResolvedValue(ok([])),
    ...api,
  };
  renderWithApi(
    <TooltipProvider delayDuration={0}>
      <MemoryRouter initialEntries={['/review?review=r1']}>
        <ReviewPage />
      </MemoryRouter>
    </TooltipProvider>,
    backend,
  );
  return { ...backend, user: userEvent.setup() };
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  mocks.askChat = undefined;
  mocks.threads.activeId = 'c1';
  mocks.threads.ensureActive.mockResolvedValue('c1');
  mocks.index.open.mockResolvedValue(undefined);
  useReviewViewStore.setState(initialView, true);
  usePaletteCommandsStore.setState({ commands: new Map() });
  setDraft(conversationDraftKey('c1'), '');
});

describe('the chat column', () => {
  it('sits beside the columns, on the right, at its width', async () => {
    renderPage();
    const strip = await screen.findByTestId('strip');
    const chat = await screen.findByRole('region', { name: 'Chat about this review' });
    expect(chat).toHaveTextContent('chat of r1');
    expect(chat).toHaveStyle({ width: `${DEFAULT_CHAT_PX}px` });
    expect(strip.compareDocumentPosition(chat) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('collapses to nothing with ⌘J and comes back', async () => {
    renderPage();
    await screen.findByTestId('strip');
    await screen.findByTestId('chat');
    press('j', mod);
    expect(chatColumn()).not.toBeInTheDocument();
    expect(view().chatOpen).toBe(false);
    expect(screen.getByTestId('strip')).toBeInTheDocument();
    press('j', mod);
    expect(await screen.findByTestId('chat')).toBeInTheDocument();
  });

  it('is shown and hidden by the toolbar\'s button too, which says which it is', async () => {
    const { user } = renderPage();
    const button = await screen.findByRole('button', { name: 'Chat' });
    expect(button).toHaveAttribute('aria-pressed', 'true');
    await user.click(button);
    expect(chatColumn()).not.toBeInTheDocument();
    expect(button).toHaveAttribute('aria-pressed', 'false');
  });

  it('moves to the left of the columns with ⌘⇧L, and back', async () => {
    renderPage();
    const strip = await screen.findByTestId('strip');
    press('L', { ...mod, shiftKey: true });
    const chat = await screen.findByRole('region', { name: 'Chat about this review' });
    expect(view().chatSide).toBe('left');
    expect(strip.compareDocumentPosition(chat) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
    press('L', { ...mod, shiftKey: true });
    expect(view().chatSide).toBe('right');
  });

  it('is as wide as the reader dragged it, and the width is kept', async () => {
    renderPage();
    const handle = await screen.findByRole('separator', { name: 'Resize chat' });
    expect(handle).toHaveAttribute('aria-valuenow', String(DEFAULT_CHAT_PX));
    // The chat is right of its handle, so the left arrow widens it.
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(view().chatWidth).toBe(DEFAULT_CHAT_PX + 24);
    expect(chatColumn()).toHaveStyle({ width: `${DEFAULT_CHAT_PX + 24}px` });
    fireEvent.doubleClick(handle);
    expect(view().chatWidth).toBe(DEFAULT_CHAT_PX);
  });

  it('is resized from the handle on its other side when it is on the left', async () => {
    view().swapChatSide();
    renderPage();
    const handle = await screen.findByRole('separator', { name: 'Resize chat' });
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(view().chatWidth).toBe(DEFAULT_CHAT_PX + 24);
  });

  it('starts a first thread only while it is showing', async () => {
    renderPage();
    await screen.findByTestId('chat');
    await waitFor(() => expect(mocks.threadOptions).toHaveBeenLastCalledWith(expect.objectContaining({ reviewId: 'r1', root: ROOT, autoCreate: true })));
    press('j', mod);
    await waitFor(() => expect(mocks.threadOptions).toHaveBeenLastCalledWith(expect.objectContaining({ autoCreate: false })));
  });

  it('opens for a tangent of one of its threads put in the panel, and for no other thread’s', async () => {
    mocks.threads.threads = [{ id: 'c1' }];
    renderPage();
    await screen.findByTestId('strip');
    press('j', mod);
    expect(view().chatOpen).toBe(false);

    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'another-review-thread', tangentId: 't9' } }));
    expect(view().chatOpen).toBe(false);
    act(() => conversationUiStore.setState({ requestedTangent: { parentId: 'c1', tangentId: 't1' } }));
    expect(view().chatOpen).toBe(true);
    act(() => conversationUiStore.setState({ requestedTangent: null }));
    mocks.threads.threads = [];
  });

  it('starts none for a review that has not loaded', () => {
    renderPage({ gitReviewGet: vi.fn().mockReturnValue(new Promise(() => undefined)) });
    expect(mocks.threadOptions).not.toHaveBeenCalledWith(expect.objectContaining({ autoCreate: true }));
  });

  it('cycles chat through compact, half, wide, and back while preserving strip, drag-resize, and line reveal', async () => {
    const { user } = renderPage();
    const strip = await screen.findByTestId('strip');
    const chat = await screen.findByRole('region', { name: 'Chat about this review' });
    const stripPane = strip.parentElement?.parentElement;

    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(chat).toHaveStyle({ width: `${DEFAULT_CHAT_PX}px` });
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toBeInTheDocument();
    expect(stripPane).not.toHaveClass('hidden');

    // Click 1: compact -> half (50% split, strip and resize handle stay visible).
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(chat).toHaveAttribute('data-expand-stage', 'half');
    expect(chat).toHaveAttribute('data-expanded', 'true');
    expect(chat).toHaveStyle({ width: '50%' });
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toBeInTheDocument();
    expect(stripPane).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat to widescreen' })).toHaveAttribute('aria-pressed', 'true');

    // Revealing lines while halfway expanded scrolls directly without collapsing half split.
    act(() => {
      revealOnDiskInReview('src/a.rs', { first: 2, last: 3 });
    });
    expect(chat).toHaveAttribute('data-expand-stage', 'half');
    expect(mocks.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 2, 2);

    // Click 2: half -> wide (full widescreen, strip hidden but still mounted).
    await user.click(screen.getByRole('button', { name: 'Expand chat to widescreen' }));
    expect(chat).toHaveAttribute('data-expand-stage', 'wide');
    expect(chat).toHaveAttribute('data-expanded', 'true');
    expect(screen.queryByRole('separator', { name: 'Resize chat' })).not.toBeInTheDocument();
    expect(stripPane).toHaveClass('hidden');
    expect(strip).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Collapse chat' })).toHaveAttribute('aria-pressed', 'true');

    // Click 3: wide -> compact (restores normal docked width).
    await user.click(screen.getByRole('button', { name: 'Collapse chat' }));
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(chat).toHaveStyle({ width: `${DEFAULT_CHAT_PX}px` });
    expect(stripPane).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat halfway' })).not.toHaveAttribute('aria-pressed');

    // Revealing lines from widescreen chat restores the split view and then scrolls to the lines.
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    await user.click(screen.getByRole('button', { name: 'Expand chat to widescreen' }));
    expect(chat).toHaveAttribute('data-expand-stage', 'wide');
    act(() => {
      revealOnDiskInReview('src/a.rs', { first: 5, last: 7 });
    });
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(stripPane).not.toHaveClass('hidden');
    expect(mocks.revealLines).toHaveBeenLastCalledWith('src/a.rs', 'head', 5, 3);

    // Dragging/resizing the split handle from half exits half back to compact custom width.
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(chat).toHaveAttribute('data-expand-stage', 'half');
    fireEvent.keyDown(screen.getByRole('separator', { name: 'Resize chat' }), { key: 'ArrowLeft' });
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(view().chatWidth).toBe(DEFAULT_CHAT_PX + 24);
  });
});

describe('opening a review opens its folder\'s index', () => {
  it('for the repository the review reads', async () => {
    renderPage();
    await waitFor(() => expect(mocks.index.open).toHaveBeenCalledWith(ROOT, expect.any(Function)));
  });

  it('not for a review with no folder on this computer', async () => {
    renderPage({}, reviewFixture({ root: null }));
    await screen.findByTestId('strip');
    expect(mocks.index.open).not.toHaveBeenCalled();
  });
});

describe('asking the chat', () => {
  it('about the lines the strip hands over: the chat opens with them as its chip, and takes the cursor', async () => {
    view().setChatOpen(false);
    renderPage();
    await screen.findByTestId('strip');
    expect(mocks.askChat).toBeTypeOf('function');
    act(() => mocks.askChat?.({ path: 'src/a.rs', side: 'head', selection: { start: 11, count: 2 } }));
    expect(view()).toMatchObject({
      chatOpen: true,
      focusedPath: 'src/a.rs',
      selection: { path: 'src/a.rs', side: 'head', startLine: 11, lineCount: 2 },
    });
    expect(await screen.findByTestId('chat')).toHaveAttribute('data-focus-request', '1');
  });

  it('through "Review with AI": the message is composed for the filter and sent in the review\'s thread', async () => {
    mocks.sendMessage.mockResolvedValue('answered');
    const gitReviewComposeAiPass = vi.fn().mockResolvedValue(ok('Read each of the 2 files…'));
    // Two files fit one turn, so nothing is started in the background.
    const gitReviewStartAiPass = vi.fn().mockResolvedValue(ok({ mode: 'turn', files: 2, notCovered: 0, jobId: null, verify: false }));
    const { user } = renderPage({ gitReviewComposeAiPass, gitReviewStartAiPass });
    await user.click(await screen.findByRole('button', { name: 'Review with AI' }));
    await waitFor(() => expect(mocks.sendMessage).toHaveBeenCalledWith('Read each of the 2 files…', 'c1'));
    expect(gitReviewComposeAiPass).toHaveBeenCalledWith('r1', expect.objectContaining({ hideGenerated: false }));
  });

  it('through the review\'s menu: the unsent comments go in the composer of its thread', async () => {
    const handoff = { text: '# Review comments\n\n- must fix\n', commentIds: ['k1', 'k2', 'k3'] };
    const gitReviewComposeHandoff = vi.fn().mockResolvedValue(ok(handoff));
    const { user } = renderPage({ gitReviewComposeHandoff }, reviewFixture({ unsentComments: 3 }));
    await user.click(await screen.findByRole('button', { name: 'More' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Send 3 comments to chat' }));
    await waitFor(() => expect(readDraft(conversationDraftKey('c1'))).toBe(handoff.text));
    expect(gitReviewComposeHandoff).toHaveBeenCalledWith('r1', 'unsent');
  });
});

describe('where the chat\'s references open', () => {
  it('shows the lines in their column when it is on screen, marking them on their side', async () => {
    renderPage();
    await screen.findByTestId('strip');
    act(() => revealInReview({ at: 'inSnapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' }, { first: 7, last: 8 }));
    expect(mocks.revealLines).toHaveBeenCalledWith('src/a.rs', 'base', 7, 2);
    expect(view().selection).toEqual({ path: 'src/a.rs', side: 'base', startLine: 7, lineCount: 2 });
    expect(screen.queryByRole('region', { name: 'Reference' })).not.toBeInTheDocument();
  });

  it('opens a read-only column for another round, and closes it again', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    act(() => revealInReview({ at: 'inSnapshot', snapshotId: 'older', side: 'head', path: 'src/a.rs' }, { first: 3, last: 3 }));
    const reference = await screen.findByRole('region', { name: 'Reference' });
    expect(reference).toHaveTextContent('snapshot: src/a.rs {"first":3,"last":3}');
    expect(mocks.scrollToPath).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Close reference' }));
    expect(screen.queryByRole('region', { name: 'Reference' })).not.toBeInTheDocument();
  });

  it('opens a file at a commit, and a file on disk when the head is not the working tree', async () => {
    renderPage();
    await screen.findByTestId('strip');
    act(() => revealInReview({ at: 'atCommit', commit: 'd4e5f6a', path: 'src/b.rs' }, null));
    expect(await screen.findByRole('region', { name: 'Reference' })).toHaveTextContent('commit: src/b.rs');
    act(() => revealOnDiskInReview('docs/readme.md', null));
    await waitFor(() => expect(screen.getByRole('region', { name: 'Reference' })).toHaveTextContent('disk: docs/readme.md'));
  });

  it('opens the head side of the column for a folder reference when the head is the working tree', async () => {
    renderPage();
    await screen.findByTestId('strip');
    act(() => revealOnDiskInReview('src/b.rs', { first: 2, last: 2 }));
    expect(mocks.revealLines).toHaveBeenCalledWith('src/b.rs', 'head', 2, 1);
    expect(view().selection).toEqual({ path: 'src/b.rs', side: 'head', startLine: 2, lineCount: 1 });
  });

  it('brings the strip back from the map at that file, and shows the lines once it is there', async () => {
    renderPage();
    await screen.findByTestId('strip');
    act(() => view().setZoom('map'));
    await waitFor(() => expect(screen.queryByTestId('strip')).not.toBeInTheDocument());
    act(() => revealInReview({ at: 'inSnapshot', snapshotId: 's1', side: 'head', path: 'src/b.rs' }, { first: 4, last: 4 }));
    await screen.findByTestId('strip');
    expect(view()).toMatchObject({ zoom: 'strip', focusedPath: 'src/b.rs' });
    expect(mocks.revealLines).toHaveBeenCalledExactlyOnceWith('src/b.rs', 'head', 4, 1);
  });

  it('tells each turn what the page shows', async () => {
    renderPage();
    await screen.findByTestId('strip');
    view().setFocusedPath('src/a.rs');
    view().setVisiblePaths(['src/a.rs', 'src/b.rs']);
    expect(reviewFocusFor('r1')).toMatchObject({ reviewId: 'r1', snapshotId: 's1', path: 'src/a.rs', visiblePaths: ['src/a.rs', 'src/b.rs'] });
  });
});
