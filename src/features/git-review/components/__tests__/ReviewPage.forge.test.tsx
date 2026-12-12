import type { Ref } from 'react';

import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { isMacOS } from '@/config/shortcuts';
import { usePaletteCommandsStore } from '@/features/palette/stores/paletteCommandsStore';
import type * as Wire from '@/lib/bindings';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { discussionFixture } from '../../__tests__/discussionFixtures';
import {
  listFixture,
  ok,
  presetFixture,
  repositoryFixture,
  reviewFixture,
  ROOT,
  settingsFixture,
} from '../../__tests__/fixtures';
import { useForgePublishStore } from '../../stores/forgePublishStore';
import { useForgeViewStore } from '../../stores/forgeViewStore';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import {
  capabilitiesFixture,
  changeRequestFixture,
  hostFixture,
  linkedReviewFixture,
  ownCommentFixture,
  READ_ONLY_CAPABILITIES,
} from '../forge/__tests__/forgeFixtures';
import { ReviewPage } from '../ReviewPage';

import type { ColumnStripHandle } from '../ColumnStrip';

const mocks = vi.hoisted(() => ({ handle: vi.fn(), scrollToPath: vi.fn() }));
const chat = vi.hoisted(() => ({
  index: { open: vi.fn().mockResolvedValue(undefined) },
  threads: { threads: [], activeId: null, preparing: false, error: null, select: vi.fn(), create: vi.fn(), remove: vi.fn(), retry: vi.fn(), ensureActive: vi.fn() },
}));

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());
vi.mock('@/features/explorer', () => ({
  useExplorerFolders: () => ({ folders: [] }),
  useExplorerIndexCommands: () => chat.index,
}));
vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div data-testid="markdown">{content}</div>,
}));
vi.mock('../ReviewChat', () => ({ ReviewChat: () => <div>chat column</div> }));
vi.mock('../../hooks/useReviewThread', () => ({ useReviewThread: () => chat.threads }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { sendMessage: () => void }) => unknown) => select({ sendMessage: vi.fn() }),
}));
vi.mock('../ColumnStrip', async () => {
  const { useImperativeHandle: imperativeHandle } = await vi.importActual<typeof import('react')>('react');
  return {
    ColumnStrip: ({ review, files, ref }: { review: Wire.GitReviewDto; files: Wire.FileChangeDto[]; ref?: Ref<ColumnStripHandle> }) => {
      imperativeHandle(ref, () => ({ handle: mocks.handle, scrollToPath: mocks.scrollToPath, revealLines: vi.fn() }), []);
      return (
        <div data-testid="strip" role="region" aria-label="Changed files">
          {review.snapshot.id}: {files.map((file) => file.path).join(', ')}
        </div>
      );
    },
  };
});

const mod = isMacOS() ? { metaKey: true } : { ctrlKey: true };
const initialView = useReviewViewStore.getInitialState();
type Api = Parameters<typeof renderWithApi>[1];

const outcome = (over: Partial<Wire.SyncOutcomeDto> = {}): Wire.SyncOutcomeDto => ({
  changed: false,
  newThreads: 0,
  updatedThreads: 0,
  removedThreads: 0,
  headMoved: false,
  ...over,
});

function renderPage(review: Wire.GitReviewDto, api: Api = {}, route = '/review?review=r1') {
  const backend = {
    gitReviewGet: vi.fn().mockResolvedValue(ok(review)),
    gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture(['src/a.rs', 'src/b.rs']))),
    gitReviewList: vi.fn().mockResolvedValue(ok([])),
    gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture())),
    gitReviewPresets: vi.fn().mockResolvedValue(ok([presetFixture()])),
    gitReviewOpenRepository: vi.fn().mockResolvedValue(ok(repositoryFixture())),
    gitReviewListRefs: vi.fn().mockResolvedValue(ok([])),
    gitReviewDiscussions: vi.fn().mockResolvedValue(ok([])),
    gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([hostFixture()])),
    gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture())),
    gitReviewTimeline: vi.fn().mockResolvedValue(ok({ items: [], truncated: false })),
    gitReviewSyncForge: vi.fn().mockResolvedValue(ok(outcome())),
    gitReviewRefresh: vi.fn().mockResolvedValue(
      ok({ review, moved: 0, outdated: 0, fileGone: 0 } satisfies Wire.RefreshOutcomeDto),
    ),
    ...api,
  };
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <MemoryRouter initialEntries={[route]}>
        <ReviewPage />
      </MemoryRouter>
    </TooltipProvider>,
    backend,
  );
  return { ...view, ...backend, user: userEvent.setup() };
}

const linked = (over: Partial<Wire.GitReviewDto> = {}) => linkedReviewFixture({ id: 'r1', root: ROOT, ...over });
const press = (key: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(document.body, { key, ...init });
const overview = () => screen.getByRole('region', { name: 'Overview' });

beforeEach(() => {
  mocks.handle.mockReset().mockReturnValue(true);
  localStorage.clear();
  useReviewViewStore.setState(initialView, true);
  useForgeViewStore.setState(useForgeViewStore.getInitialState(), true);
  useForgePublishStore.setState({ submitOpen: false });
  usePaletteCommandsStore.setState({ commands: new Map() });
});

describe('a review linked to a change request', () => {
  it('shows the change request beside the columns, once the host has been asked', async () => {
    const { gitReviewSyncForge, gitReviewChangeRequest } = renderPage(linked());
    expect(await screen.findByRole('heading', { name: 'Add column strip' })).toBeInTheDocument();
    expect(within(overview()).getByText('Merge request !12')).toBeInTheDocument();
    expect(await screen.findByTestId('strip')).toBeInTheDocument();
    expect(gitReviewChangeRequest).toHaveBeenCalledWith('r1');
    await waitFor(() => expect(gitReviewSyncForge).toHaveBeenCalledWith('r1'));
  });

  it('adds the change request, how it is syncing and the Overview switch to the toolbar', async () => {
    renderPage(linked());
    const toolbar = await screen.findByRole('banner', { name: 'Review toolbar' });
    expect(within(toolbar).getByText('!12')).toBeInTheDocument();
    expect(within(toolbar).getByText('Reading from GitLab')).toBeInTheDocument();
    expect(within(toolbar).getByRole('button', { name: 'Overview' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('puts Submit review in the line under the columns, which stays when the toolbar is folded away', async () => {
    renderPage(linked());
    const footer = await screen.findByLabelText('Review progress');
    expect(await within(footer).findByRole('button', { name: 'Submit review' })).toBeInTheDocument();
    expect(within(screen.getByRole('banner', { name: 'Review toolbar' })).queryByRole('button', { name: /Submit review/ })).not.toBeInTheDocument();
  });

  it('hides the Overview from the toolbar, and shows it there again', async () => {
    const { user } = renderPage(linked());
    await screen.findByRole('heading', { name: 'Add column strip' });
    const toolbar = screen.getByRole('banner', { name: 'Review toolbar' });
    await user.click(within(toolbar).getByRole('button', { name: 'Overview' }));
    expect(screen.queryByRole('region', { name: 'Overview' })).not.toBeInTheDocument();
    await user.click(within(toolbar).getByRole('button', { name: 'Overview' }));
    expect(overview()).toBeInTheDocument();
  });

  it('goes to the Overview on o, and back to the columns on o', async () => {
    renderPage(linked());
    await screen.findByRole('heading', { name: 'Add column strip' });
    press('o');
    await waitFor(() => expect(overview()).toHaveFocus());
    press('o');
    await waitFor(() => expect(screen.getByTestId('strip').parentElement).toHaveFocus());
  });

  it('shows a hidden or folded Overview on o', async () => {
    useForgeViewStore.setState({ overview: 'hidden' });
    renderPage(linked());
    await screen.findByTestId('strip');
    expect(screen.queryByRole('region', { name: 'Overview' })).not.toBeInTheDocument();
    press('o');
    await waitFor(() => expect(overview()).toHaveFocus());
    expect(useForgeViewStore.getState().overview).toBe('pinned');
  });

  it('refreshes the review and then asks the host again, so the new round is read against what the host holds now', async () => {
    const { user, gitReviewRefresh, gitReviewSyncForge } = renderPage(linked());
    await screen.findByRole('heading', { name: 'Add column strip' });
    await waitFor(() => expect(gitReviewSyncForge).toHaveBeenCalledTimes(1));
    await user.click(within(screen.getByRole('banner', { name: 'Review toolbar' })).getByRole('button', { name: 'Refresh' }));
    expect(gitReviewRefresh).toHaveBeenCalledWith('r1');
    await waitFor(() => expect(gitReviewSyncForge).toHaveBeenCalledTimes(2));
  });

  it('says the change request has new commits, lights Refresh, and refreshes from the same words', async () => {
    const { user, gitReviewRefresh } = renderPage(linked(), { gitReviewSyncForge: vi.fn().mockResolvedValue(ok(outcome({ headMoved: true }))) });
    const toolbar = await screen.findByRole('banner', { name: 'Review toolbar' });
    const moved = await within(toolbar).findByRole('button', { name: 'New commits · Refresh' });
    expect(within(toolbar).getByRole('button', { name: 'Refresh' })).toHaveAttribute('title', 'The change request has new commits (r)');
    await user.click(moved);
    expect(gitReviewRefresh).toHaveBeenCalledWith('r1');
  });
});

describe('submitting the review', () => {
  const submit = () => press('Enter', { ...mod, shiftKey: true });

  it('opens the Submit review dialog on ⌘⇧↵, listing what is pending', async () => {
    const pending = discussionFixture({ id: 'dp', comments: [ownCommentFixture({ id: 'cp', body: 'Fix this', publishState: 'pending' })] });
    renderPage(linked(), { gitReviewDiscussions: vi.fn().mockResolvedValue(ok([pending])) });
    await screen.findByRole('heading', { name: 'Add column strip' });
    await screen.findByRole('button', { name: 'Submit review (1)' });
    submit();
    const dialog = await screen.findByRole('dialog', { name: 'Submit review' });
    expect(within(dialog).getByText('1 comment will be published')).toBeInTheDocument();
  });

  it('opens it from the toolbar’s button', async () => {
    const { user } = renderPage(linked());
    await user.click(await screen.findByRole('button', { name: 'Submit review' }));
    expect(await screen.findByRole('dialog', { name: 'Submit review' })).toBeInTheDocument();
  });

  it('does nothing on a host that can only be read: there is no review to submit', async () => {
    renderPage(linked(), { gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture({ capabilities: READ_ONLY_CAPABILITIES }))) });
    await screen.findByRole('heading', { name: 'Add column strip' });
    expect(screen.queryByRole('button', { name: /Submit review/ })).not.toBeInTheDocument();
    submit();
    await waitFor(() => expect(useForgePublishStore.getState().submitOpen).toBe(false));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('is not a key of a review of local changes', async () => {
    renderPage(reviewFixture({ id: 'r1' }));
    await screen.findByTestId('strip');
    submit();
    expect(useForgePublishStore.getState().submitOpen).toBe(false);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    press('o');
    expect(mocks.handle).toHaveBeenCalledWith('overview');
  });
});

describe('a review of local changes', () => {
  it('has no Overview, no change request in the toolbar and asks no host', async () => {
    const { gitReviewChangeRequest, gitReviewSyncForge, gitReviewForgeHosts } = renderPage(reviewFixture({ id: 'r1' }));
    await screen.findByTestId('strip');
    expect(screen.queryByRole('region', { name: 'Overview' })).not.toBeInTheDocument();
    const toolbar = screen.getByRole('banner', { name: 'Review toolbar' });
    expect(within(toolbar).queryByRole('button', { name: 'Overview' })).not.toBeInTheDocument();
    expect(within(toolbar).queryByRole('button', { name: /Submit review/ })).not.toBeInTheDocument();
    expect(gitReviewChangeRequest).not.toHaveBeenCalled();
    expect(gitReviewSyncForge).not.toHaveBeenCalled();
    expect(gitReviewForgeHosts).not.toHaveBeenCalled();
  });
});

describe('a host that allows less', () => {
  it.each([
    ['no request for changes', capabilitiesFixture({ requestChanges: false }), ['Comment', 'Approve']],
    ['no approval or request for changes', capabilitiesFixture({ approve: false, requestChanges: false }), ['Comment']],
  ])('offers only the verdicts a host with %s allows', async (_name, capabilities, verdicts) => {
    const { user } = renderPage(linked(), {
      gitReviewChangeRequest: vi.fn().mockResolvedValue(ok(changeRequestFixture({ capabilities }))),
    });
    await user.click(await screen.findByRole('button', { name: 'Submit review' }));
    const dialog = await screen.findByRole('dialog', { name: 'Submit review' });
    const radios = within(dialog).getAllByRole('radio').map((radio) => radio.parentElement?.textContent);
    expect(radios).toEqual(verdicts);
  });
});
