import type { Ref } from 'react';

import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { isMacOS } from '@/config/shortcuts';
import { usePaletteCommandsStore } from '@/features/palette/stores/paletteCommandsStore';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { anchorFixture, discussionFixture } from '../../__tests__/discussionFixtures';
import { fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import {
  failed,
  fileFixture,
  listFixture,
  ok,
  presetFixture,
  repositoryFixture,
  reviewFixture,
  ROOT,
  settingsFixture,
  summaryFixture,
} from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useEditViewStore } from '../../stores/editViewStore';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ReviewPage } from '../ReviewPage';

import type { ColumnStripHandle } from '../ColumnStrip';

const mocks = vi.hoisted(() => ({
  handle: vi.fn(),
  scrollToPath: vi.fn(),
  revealLines: vi.fn(),
}));

// The chat column has its own tests (ReviewPage.chat.test.tsx); here it is only a column that can be seen.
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
vi.mock('../ReviewChat', () => ({
  ReviewChat: ({ onToggleExpand }: { onToggleExpand?: () => void }) => (
    <div>chat column<button type="button" onClick={onToggleExpand}>Expand chat</button></div>
  ),
}));
vi.mock('../../hooks/useReviewThread', () => ({ useReviewThread: () => chat.threads }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { sendMessage: () => void }) => unknown) => select({ sendMessage: vi.fn() }),
}));
vi.mock('../ColumnStrip', async () => {
  const { useImperativeHandle: imperativeHandle } = await vi.importActual<typeof import('react')>('react');
  return {
    ColumnStrip: ({ review, files, ref }: { review: Wire.GitReviewDto; files: Wire.FileChangeDto[]; ref?: Ref<ColumnStripHandle> }) => {
      imperativeHandle(ref, () => ({ handle: mocks.handle, scrollToPath: mocks.scrollToPath, revealLines: mocks.revealLines }), []);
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
const initialEdit = useEditViewStore.getInitialState();

function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

type Api = Parameters<typeof renderWithApi>[1];

function renderPage(api: Api = {}, route = '/review?review=r1') {
  const gitReviewGet = vi.fn().mockResolvedValue(ok(reviewFixture()));
  const gitReviewFiles = vi.fn().mockResolvedValue(ok(listFixture(['src/a.rs', 'src/b.rs', 'README.md'])));
  const backend = {
    gitReviewGet,
    gitReviewFiles,
    gitReviewList: vi.fn().mockResolvedValue(ok([])),
    gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture())),
    gitReviewPresets: vi.fn().mockResolvedValue(ok([])),
    gitReviewOpenRepository: vi.fn().mockResolvedValue(ok(repositoryFixture())),
    gitReviewListRefs: vi.fn().mockResolvedValue(ok([])),
    gitReviewDiscussions: vi.fn().mockResolvedValue(ok([])),
    ...api,
  };
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <MemoryRouter initialEntries={[route]}>
        {/* As in the app: another page's route takes the place of Review's. */}
        <Routes>
          <Route path="/review" element={<ReviewPage />} />
          <Route path="*" element={null} />
        </Routes>
        <Where />
      </MemoryRouter>
    </TooltipProvider>,
    backend,
  );
  return { ...view, ...backend, user: userEvent.setup() };
}

const toolbar = () => screen.getByRole('banner', { name: 'Review toolbar' });
const press = (key: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(document.body, { key, ...init });

beforeEach(() => {
  mocks.handle.mockReset().mockReturnValue(true);
  mocks.scrollToPath.mockReset();
  mocks.revealLines.mockReset();
  localStorage.clear();
  useReviewViewStore.setState(initialView, true);
  useEditViewStore.setState(initialEdit, true);
  resetFileEdit();
  usePaletteCommandsStore.setState({ commands: new Map() });
  useToastStore.setState({ toasts: [] });
});

describe('the page', () => {
  it('is the start screen without a review', async () => {
    renderPage({}, '/review');
    expect(await screen.findByRole('heading', { name: 'Review' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Document or Draft\b/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Folder\b/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Choose a repository…/ })).toBeInTheDocument();
    expect(screen.queryByRole('banner', { name: 'Review toolbar' })).not.toBeInTheDocument();
    expect(screen.queryByTestId('strip')).not.toBeInTheDocument();
  });

  it('is the start screen with a repository asked for by path', async () => {
    renderPage({}, `/review?root=${encodeURIComponent(ROOT)}`);
    expect(await screen.findByRole('tab', { name: 'Uncommitted' })).toBeInTheDocument();
  });

  it('opens a review: its toolbar and its columns', async () => {
    const { gitReviewGet, gitReviewFiles } = renderPage();
    const strip = await screen.findByTestId('strip');
    expect(strip).toHaveTextContent('s1: src/a.rs, src/b.rs, README.md');
    expect(gitReviewGet).toHaveBeenCalledWith('r1');
    expect(gitReviewFiles).toHaveBeenCalledWith('r1', 's1', EMPTY_FILTER);
    expect(toolbar()).toBeInTheDocument();
  });

  it('waits for the review, then for its files', async () => {
    renderPage({ gitReviewFiles: vi.fn().mockReturnValue(new Promise(() => undefined)) });
    expect(screen.getByRole('status', { name: 'Opening the review…' })).toBeInTheDocument();
    expect(await screen.findByRole('status', { name: 'Reading the changes…' })).toBeInTheDocument();
    expect(toolbar()).toBeInTheDocument();
  });

  it('says so when the review cannot be opened, and goes back to the start', async () => {
    const { user } = renderPage({ gitReviewGet: vi.fn().mockResolvedValue(failed('That review is gone.')) });
    expect(await screen.findByText("This review couldn't be opened")).toBeInTheDocument();
    expect(screen.getByText('That review is gone.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Back to reviews' }));
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/);
  });

  it('starts each review with no discussion folded, no comment being written and no question being asked', async () => {
    useDiscussionViewStore.setState({
      folds: { old: true },
      composer: { path: 'src/a.rs', side: 'head', startLine: 1, lineCount: 1 },
      asking: { path: 'src/a.rs', side: 'head', startLine: 1, lineCount: 1 },
    });
    renderPage();
    await screen.findByTestId('strip');
    expect(useDiscussionViewStore.getState()).toMatchObject({ folds: {}, composer: null, asking: null });
  });

  it('starts with nothing collapsed, focused or selected', async () => {
    useReviewViewStore.setState({ collapsed: { 'src/a.rs': true }, focusedPath: 'src/a.rs', selection: { path: 'src/a.rs', side: 'head', startLine: 1, lineCount: 2 } });
    renderPage();
    await screen.findByTestId('strip');
    expect(useReviewViewStore.getState()).toMatchObject({ collapsed: {}, focusedPath: null, selection: null });
  });
});

describe('when there is nothing to show', () => {
  it('says the comparison has no changes', async () => {
    renderPage({ gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture([]))) });
    expect(await screen.findByText('Nothing to review: the working tree matches HEAD.')).toBeInTheDocument();
    expect(screen.queryByTestId('strip')).not.toBeInTheDocument();
  });

  it('says another comparison\'s words for it', async () => {
    renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(reviewFixture({ comparison: { mode: 'staged' } }))),
      gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture([]))),
    });
    expect(await screen.findByText('Nothing to review: nothing is staged.')).toBeInTheDocument();
  });

  it('says the filter hides all of it, and clears the filter on request', async () => {
    const quiet = presetFixture({ id: 'p1', name: 'Quiet', filter: { ...EMPTY_FILTER, hideGenerated: true } });
    const gitReviewFiles = vi.fn((_review: string, _snapshot: string, filter: Wire.FilterDto) =>
      Promise.resolve(ok(filter.hideGenerated ? listFixture([], { total: 23, hiddenBy: [{ reason: 'generated', count: 23 }] }) : listFixture(['src/a.rs']))),
    );
    const { user } = renderPage({
      gitReviewFiles,
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' }))),
      gitReviewPresets: vi.fn().mockResolvedValue(ok([quiet])),
    });
    expect(await screen.findByText(/All 23 files are hidden by the filter/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Clear filter' }));
    expect(await screen.findByTestId('strip')).toHaveTextContent('s1: src/a.rs');
    expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's1', EMPTY_FILTER);
  });

  it('says why the filter could not be applied, and clears it on request', async () => {
    const gitReviewFiles = vi
      .fn()
      .mockResolvedValueOnce(ok(listFixture(['src/a.rs'])))
      .mockResolvedValue(failed('"[" is not a valid pattern.'));
    const { user } = renderPage({ gitReviewFiles });
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Hide viewed files' }));
    expect(await screen.findByText(/The filter couldn't be applied: "\[" is not a valid pattern\./)).toBeInTheDocument();
    gitReviewFiles.mockResolvedValue(ok(listFixture(['src/a.rs'])));
    await user.click(screen.getByRole('button', { name: 'Clear filter' }));
    expect(await screen.findByTestId('strip')).toBeInTheDocument();
  });
});

describe('the filter', () => {
  it('opens through the preset last applied in the repository', async () => {
    const quiet = presetFixture({ id: 'p1', name: 'Quiet', filter: { ...EMPTY_FILTER, hideGenerated: true } });
    const gitReviewFiles = vi.fn().mockResolvedValue(ok(listFixture(['src/a.rs'])));
    renderPage({
      gitReviewFiles,
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' }))),
      gitReviewPresets: vi.fn().mockResolvedValue(ok([quiet])),
    });
    await screen.findByTestId('strip');
    // The list is read once, through the preset: never first through no filter.
    expect(gitReviewFiles).toHaveBeenCalledTimes(1);
    expect(gitReviewFiles).toHaveBeenCalledWith('r1', 's1', quiet.filter);
    expect(within(screen.getByRole('group', { name: 'Filter' })).getByText('Hide generated')).toBeInTheDocument();
  });

  it('remembers the preset a person applies, and filters through it', async () => {
    const quiet = presetFixture({ id: 'p1', name: 'Quiet', filter: { ...EMPTY_FILTER, hideViewed: true } });
    const gitReviewSetRepositorySettings = vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' })));
    const gitReviewFiles = vi.fn().mockResolvedValue(ok(listFixture(['src/a.rs'])));
    const { user } = renderPage({ gitReviewFiles, gitReviewPresets: vi.fn().mockResolvedValue(ok([quiet])), gitReviewSetRepositorySettings });
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Presets' }));
    await user.click(await screen.findByRole('button', { name: /^Quiet/ }));
    await waitFor(() => expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's1', quiet.filter));
    await waitFor(() => expect(gitReviewSetRepositorySettings).toHaveBeenCalledWith(settingsFixture({ lastPresetId: 'p1' })));
  });

  it('is read through again when a chip is added', async () => {
    const { gitReviewFiles, user } = renderPage();
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Hide generated files' }));
    await waitFor(() => expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's1', { ...EMPTY_FILTER, hideGenerated: true }));
  });
});

describe('the toolbar', () => {
  it('names the repository and the review, and totals what changed', async () => {
    renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(reviewFixture({ title: 'main…feat/review', added: 412, removed: 97, filesChanged: 23 }))),
    });
    await screen.findByTestId('strip');
    expect(within(toolbar()).getByText('lattice')).toBeInTheDocument();
    expect(within(toolbar()).getByRole('button', { name: /main…feat\/review/ })).toBeInTheDocument();
    expect(within(toolbar()).getByText('+412')).toBeInTheDocument();
    expect(within(toolbar()).getByText('−97')).toBeInTheDocument();
    expect(within(toolbar()).getByText('23 files')).toBeInTheDocument();
  });

  it('counts the files viewed among those the backend returned', async () => {
    renderPage({
      gitReviewFiles: vi.fn().mockResolvedValue(
        ok(listFixture([fileFixture('a.rs', { viewed: 'yes' }), fileFixture('b.rs', { viewed: 'changedSince' }), fileFixture('c.rs')])),
      ),
    });
    expect(await within(await screen.findByRole('banner', { name: 'Review toolbar' })).findByText('1 of 3 viewed')).toBeInTheDocument();
  });

  it('says when the totals are not yet complete, and when not every file is listed', async () => {
    renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(reviewFixture({ statsComplete: false, snapshot: { ...reviewFixture().snapshot, truncated: true } }))),
    });
    await screen.findByTestId('strip');
    expect(within(toolbar()).getByText('so far')).toBeInTheDocument();
    expect(within(toolbar()).getByRole('img', { name: 'Not every changed file is listed' })).toBeInTheDocument();
  });

  it('has two rows, then one with the filter summed up, then none until the top edge is touched', async () => {
    useReviewViewStore.setState({ toolbar: 'full' });
    renderPage({
      gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture(['a.rs'], { total: 10, hiddenBy: [{ reason: 'generated', count: 9 }] }))),
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' }))),
      gitReviewPresets: vi.fn().mockResolvedValue(ok([presetFixture({ filter: { ...EMPTY_FILTER, hideGenerated: true, hideViewed: true } })])),
    });
    await screen.findByTestId('strip');
    expect(within(toolbar()).getByRole('group', { name: 'Filter' })).toBeInTheDocument();
    expect(within(toolbar()).getByRole('group', { name: 'View' })).toBeInTheDocument();

    act(() => useReviewViewStore.getState().cycleToolbar());
    expect(within(toolbar()).queryByRole('group', { name: 'Filter' })).not.toBeInTheDocument();
    expect(within(toolbar()).getByText('Filter: 2 rules · 9 hidden')).toBeInTheDocument();

    act(() => useReviewViewStore.getState().cycleToolbar());
    expect(screen.queryByRole('banner', { name: 'Review toolbar' })).not.toBeInTheDocument();
    const edge = document.querySelector('.review-toolbar-edge') as HTMLElement;
    expect(edge).toBeInTheDocument();
    fireEvent.mouseEnter(edge);
    expect(toolbar()).toBeInTheDocument();
    expect(within(toolbar()).getByRole('group', { name: 'Filter' })).toBeInTheDocument();
    fireEvent.mouseLeave(toolbar());
    expect(screen.queryByRole('banner', { name: 'Review toolbar' })).not.toBeInTheDocument();

    act(() => useReviewViewStore.getState().cycleToolbar());
    expect(within(toolbar()).getByRole('group', { name: 'Filter' })).toBeInTheDocument();
  });

  it('keeps the hidden toolbar over the columns while something in it is open', async () => {
    useReviewViewStore.setState({ toolbar: 'hidden' });
    const { user } = renderPage();
    await screen.findByTestId('strip');
    fireEvent.mouseEnter(document.querySelector('.review-toolbar-edge') as HTMLElement);
    await user.click(within(toolbar()).getByRole('button', { name: 'Filter' }));
    await screen.findByRole('menuitem', { name: 'Status' });
    fireEvent.mouseLeave(toolbar());
    expect(toolbar()).toBeInTheDocument();
  });

  it('keeps a dialog its menu opened when the hidden toolbar folds away', async () => {
    useReviewViewStore.setState({ toolbar: 'hidden' });
    const { user } = renderPage();
    await screen.findByTestId('strip');
    fireEvent.mouseEnter(document.querySelector('.review-toolbar-edge') as HTMLElement);
    await user.click(within(toolbar()).getByRole('button', { name: 'More' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Rename…' }));
    await screen.findByRole('dialog', { name: 'Rename review' });

    // Behind a modal dialog the toolbar is out of the accessibility tree, so it is found as the DOM has it.
    const bar = document.querySelector('header[aria-label="Review toolbar"]') as HTMLElement;
    fireEvent.mouseLeave(bar);
    await waitFor(() => expect(document.querySelector('header[aria-label="Review toolbar"]')).toBeNull());
    expect(screen.getByRole('dialog', { name: 'Rename review' })).toBeInTheDocument();
  });

  it('offers the languages of every file the other rules leave, not only those the language rule shows', async () => {
    useReviewViewStore.setState({ toolbar: 'full' });
    const all = [fileFixture('a.rs', { language: 'rust' }), fileFixture('b.md', { language: 'markdown' })];
    const gitReviewFiles = vi.fn((_review: string, snapshotId: string, filter: Wire.FilterDto) =>
      Promise.resolve(
        ok(listFixture(all.filter((file) => filter.languages === null || (file.language !== null && filter.languages.includes(file.language))), { snapshotId })),
      ),
    );
    const { user } = renderPage({
      gitReviewFiles,
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture({ lastPresetId: 'p1' }))),
      gitReviewPresets: vi.fn().mockResolvedValue(ok([presetFixture({ filter: { ...EMPTY_FILTER, languages: ['rust'] } })])),
    });
    await user.click(await within(await screen.findByRole('banner', { name: 'Review toolbar' })).findByRole('button', { name: /Edit filter: Language: Rust/ }));
    expect(await screen.findByRole('checkbox', { name: 'Markdown' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Rust' })).toBeChecked();
  });

  it('refreshes the review into a new round, lit when the repository has moved', async () => {
    const stale = reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 2 } });
    const refreshed = reviewFixture({ latestSequence: 2, snapshot: { ...reviewFixture().snapshot, id: 's2', sequence: 2 } });
    const gitReviewGet = vi.fn().mockResolvedValueOnce(ok(stale)).mockResolvedValue(ok(refreshed));
    const gitReviewRefresh = vi.fn().mockResolvedValue(ok({ review: refreshed, moved: 0, outdated: 0, fileGone: 0 }));
    // Each round's list names its round, as the backend's does.
    const gitReviewFiles = vi.fn((_review: string, snapshotId: string) => Promise.resolve(ok(listFixture(['src/a.rs'], { snapshotId }))));
    const { user } = renderPage({ gitReviewGet, gitReviewRefresh, gitReviewFiles });
    const button = await within(await screen.findByRole('banner', { name: 'Review toolbar' })).findByRole('button', { name: 'Refresh' });
    expect(button).toHaveAttribute('title', expect.stringContaining('Head moved · 2 new commits'));
    await user.click(button);
    expect(gitReviewRefresh).toHaveBeenCalledWith('r1');
    await waitFor(() => expect(screen.getByTestId('strip')).toHaveTextContent('s2:'));
    expect(gitReviewFiles).toHaveBeenLastCalledWith('r1', 's2', EMPTY_FILTER);
  });

  it('says why a refresh failed', async () => {
    const { user } = renderPage({ gitReviewRefresh: vi.fn().mockResolvedValue(failed('The repository is gone.')) });
    await user.click(await screen.findByRole('button', { name: 'Refresh' }));
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }))).toEqual([
        { title: "Couldn't refresh the review", message: 'The repository is gone.' },
      ]),
    );
  });
});

describe('the file list', () => {
  it('is beside the columns and scrolls them to a file', async () => {
    const { user } = renderPage();
    const rail = await screen.findByRole('navigation', { name: 'Files in this review' });
    act(() => useReviewViewStore.getState().setFocusedPath('src/b.rs'));
    expect(within(rail).getAllByRole('button')).toHaveLength(3);
    expect(within(rail).getByRole('button', { name: /src\/b\.rs/ })).toHaveAttribute('aria-current', 'true');
    await user.click(within(rail).getByRole('button', { name: /README\.md/ }));
    expect(mocks.scrollToPath).toHaveBeenCalledWith('README.md');
  });

  it('is shown and hidden from the toolbar', async () => {
    const { user } = renderPage();
    await screen.findByRole('navigation', { name: 'Files in this review' });
    const toggle = screen.getByRole('button', { name: 'File list' });
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    await user.click(toggle);
    expect(screen.queryByRole('navigation', { name: 'Files in this review' })).not.toBeInTheDocument();
    expect(useReviewViewStore.getState().fileRailOpen).toBe(false);
  });

  it('comes back from behind an expanded chat, without being switched off', async () => {
    useReviewViewStore.setState({ chatOpen: true });
    const { user } = renderPage();
    const toggle = await screen.findByRole('button', { name: 'File list' });
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: 'Expand chat' }));
    expect(toggle).not.toHaveAttribute('aria-pressed', 'true');
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    expect(useReviewViewStore.getState()).toMatchObject({ fileRailOpen: true, chatOpen: true });
  });

  it('lists only the files the backend returned, as it returned them', async () => {
    renderPage({ gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture(['z.rs', 'a.rs'], { total: 9 }))) });
    const rail = await screen.findByRole('navigation', { name: 'Files in this review' });
    expect(within(rail).getAllByRole('button').map((button) => button.getAttribute('title'))).toEqual(['z.rs', 'a.rs']);
  });

  it('is not there when the round has no files and no discussion lost its file', async () => {
    renderPage({ gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture([]))) });
    await screen.findByText(/Nothing to review/);
    expect(screen.queryByRole('navigation', { name: 'Files in this review' })).not.toBeInTheDocument();
  });

  it('lists the discussions of files the round lost, even when the round has no files left', async () => {
    const lost = discussionFixture({ id: 'd-lost', anchorStatus: 'file_gone', anchor: anchorFixture({ path: 'src/removed.rs' }) });
    renderPage({
      gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture([]))),
      gitReviewDiscussions: vi.fn().mockResolvedValue(ok([lost])),
    });
    const rail = await screen.findByRole('navigation', { name: 'Files in this review' });
    expect(within(rail).getByRole('heading', { name: /Not in this round/ })).toBeInTheDocument();
    expect(within(rail).getByRole('button', { name: /src\/removed\.rs/ })).toBeInTheDocument();
  });
});

describe('the keys', () => {
  it('cycles the toolbar, switches the layout and wraps lines itself', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('\\', mod);
    expect(useReviewViewStore.getState().toolbar).toBe('compact');
    press('s');
    expect(useReviewViewStore.getState().diffMode).toBe('split');
    press('w');
    expect(useReviewViewStore.getState().wrap).toBe(true);
    expect(mocks.handle).not.toHaveBeenCalled();
  });

  it('keeps the s shortcut working after clicking Split or Redline layout tabs', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');

    // Click Split tab, then press s -> flips immediately to Unified.
    await user.click(screen.getByRole('tab', { name: 'Split' }));
    expect(screen.getByRole('tab', { name: 'Split', selected: true })).toBeInTheDocument();
    (document.activeElement as HTMLElement | null)?.blur();
    press('s');
    expect(useReviewViewStore.getState().diffMode).toBe('unified');
    expect(useReviewViewStore.getState().reviewModes.r1).toBe('unified');
    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();

    // Click Redline tab, then press s -> flips out of Redline to Split, then Unified.
    await user.click(screen.getByRole('tab', { name: 'Redline' }));
    expect(screen.getByRole('tab', { name: 'Redline', selected: true })).toBeInTheDocument();
    expect(useReviewViewStore.getState().diffMode).toBe('unified');
    (document.activeElement as HTMLElement | null)?.blur();
    press('s');
    expect(useReviewViewStore.getState().diffMode).toBe('split');
    expect(useReviewViewStore.getState().reviewModes.r1).toBe('split');
    expect(screen.getByRole('tab', { name: 'Split', selected: true })).toBeInTheDocument();
    press('s');
    expect(useReviewViewStore.getState().diffMode).toBe('unified');
    expect(useReviewViewStore.getState().reviewModes.r1).toBe('unified');
    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();
  });

  it('toggles only between Document and Diff on s in a single-document review without entering split or mutating global diffMode', async () => {
    useReviewViewStore.setState({ diffMode: 'split', reviewModes: {} });
    const singleDocReview = reviewFixture({
      root: null,
      comparison: { mode: 'document', head: { kind: 'file', path: '/docs/essay.md' } },
      sourceKind: 'document',
    });
    renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(singleDocReview)),
      gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture(['essay.md']))),
    });
    await screen.findByTestId('strip');

    expect(screen.getByRole('tab', { name: 'Document', selected: true })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Diff', selected: false })).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: 'Split' })).not.toBeInTheDocument();

    press('s');
    expect(useReviewViewStore.getState().reviewModes.r1).toBe('unified');
    expect(useReviewViewStore.getState().diffMode).toBe('split');
    expect(screen.getByRole('tab', { name: 'Diff', selected: true })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Document', selected: false })).toBeInTheDocument();

    press('s');
    expect(useReviewViewStore.getState().reviewModes.r1).toBe('document');
    expect(useReviewViewStore.getState().diffMode).toBe('split');
    expect(screen.getByRole('tab', { name: 'Document', selected: true })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Diff', selected: false })).toBeInTheDocument();
  });

  it('hands every other key to the columns', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('l');
    press('v');
    press('g');
    press('g');
    expect(mocks.handle.mock.calls.map(([action]) => action)).toEqual(['nextColumn', 'toggleViewed', 'firstColumn']);
  });

  it('refreshes on r when the review is stale', async () => {
    const stale = reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 1 } });
    const { gitReviewRefresh } = renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(stale)),
      gitReviewRefresh: vi.fn().mockResolvedValue(ok({ review: reviewFixture(), moved: 0, outdated: 0, fileGone: 0 })),
    });
    await screen.findByTestId('strip');
    press('r');
    await waitFor(() => expect(gitReviewRefresh).toHaveBeenCalledWith('r1'));
  });

  it('does nothing on r while nothing has moved, though the toolbar’s button still refreshes', async () => {
    const { gitReviewRefresh, user } = renderPage({
      gitReviewRefresh: vi.fn().mockResolvedValue(ok({ review: reviewFixture(), moved: 0, outdated: 0, fileGone: 0 })),
    });
    await screen.findByTestId('strip');
    press('r');
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(gitReviewRefresh).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await waitFor(() => expect(gitReviewRefresh).toHaveBeenCalledWith('r1'));
  });

  it('opens the path filter on /, showing the toolbar first', async () => {
    useReviewViewStore.setState({ toolbar: 'hidden' });
    renderPage();
    await screen.findByTestId('strip');
    press('/');
    expect(useReviewViewStore.getState().toolbar).toBe('full');
    expect(await screen.findByRole('textbox', { name: 'Path contains' })).toBeInTheDocument();
  });

  it('leaves typing alone', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Path contains' }));
    await user.type(await screen.findByRole('textbox', { name: 'Path contains' }), 'swl/jk');
    expect(mocks.handle).not.toHaveBeenCalled();
    expect(useReviewViewStore.getState()).toMatchObject({ diffMode: 'unified', wrap: false });
  });

  it('is not listened to on the start screen', () => {
    renderPage({}, '/review');
    press('w');
    expect(useReviewViewStore.getState().wrap).toBe(false);
  });
});

describe('the command palette', () => {
  const commands = () => [...usePaletteCommandsStore.getState().commands.values()];
  const named = (label: string) => commands().find((command) => command.label === label);

  it('offers a review of each repository reviewed lately, a branch, another review and the toolbar', async () => {
    renderPage({
      gitReviewList: vi.fn().mockResolvedValue(
        ok([
          summaryFixture({ id: 'r1', root: '/code/lattice' }),
          summaryFixture({ id: 'r2', root: '/code/other' }),
          summaryFixture({ id: 'r3', root: '/code/lattice' }),
        ]),
      ),
    });
    await screen.findByTestId('strip');
    await waitFor(() => expect(named('Review uncommitted changes in other')).toBeDefined());
    expect(commands().filter((command) => command.label.startsWith('Review uncommitted changes in ')).map((command) => command.label)).toEqual([
      'Review uncommitted changes in lattice',
      'Review uncommitted changes in other',
    ]);
    expect(named('Review branch…')).toBeDefined();
    expect(named('Open review…')).toBeDefined();
    expect(named('Toggle review toolbar')?.enabled).toBe(true);
  });

  it('starts a review from the palette', async () => {
    const gitReviewCreate = vi.fn().mockResolvedValue(ok(reviewFixture({ id: 'r9' })));
    renderPage({ gitReviewCreate, gitReviewList: vi.fn().mockResolvedValue(ok([summaryFixture({ root: '/code/lattice' })])) });
    await waitFor(() => expect(named('Review uncommitted changes in lattice')).toBeDefined());
    await act(async () => named('Review uncommitted changes in lattice')?.run());
    expect(gitReviewCreate).toHaveBeenCalledWith('/code/lattice', { mode: 'uncommitted', untracked: true }, undefined);
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r9'));
  });

  it('opens the repository to pick a branch in, and the list of reviews', async () => {
    renderPage();
    await screen.findByTestId('strip');
    await act(async () => named('Review branch…')?.run());
    expect(screen.getByTestId('where')).toHaveTextContent(`/review?root=${encodeURIComponent(ROOT)}`);
    await act(async () => named('Open review…')?.run());
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/);
  });

  it('cycles the toolbar only while a review is open', async () => {
    renderPage({}, '/review');
    expect(named('Toggle review toolbar')?.enabled).toBe(false);
  });

  it('is gone with the page', async () => {
    const { unmount } = renderPage();
    await screen.findByTestId('strip');
    expect(commands().length).toBeGreaterThan(0);
    unmount();
    expect(commands()).toEqual([]);
  });
});

describe('a read that fails behind what is shown', () => {
  const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

  it('leaves the page as it is and says so, when the review cannot be read again', async () => {
    const gitReviewGet = vi.fn().mockResolvedValueOnce(ok(reviewFixture())).mockResolvedValue(failed('The database is locked.'));
    const { user } = renderPage({ gitReviewGet, gitReviewRename: vi.fn().mockResolvedValue(ok(null)) });
    await screen.findByTestId('strip');
    // Renaming reads the review again.
    await user.click(within(toolbar()).getByRole('button', { name: 'More' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Rename…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Rename review' });
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), ' again');
    await user.click(within(dialog).getByRole('button', { name: 'Rename' }));
    await waitFor(() =>
      expect(toasts()).toContainEqual({ title: "Couldn't check the review for changes", message: 'The database is locked.' }),
    );
    expect(screen.getByTestId('strip')).toHaveTextContent('s1:');
    expect(toolbar()).toBeInTheDocument();
    expect(screen.queryByText("This review couldn't be opened")).not.toBeInTheDocument();
  });

  it('leaves the columns as they are and says so, when the files cannot be read again', async () => {
    const gitReviewFiles = vi
      .fn()
      .mockResolvedValueOnce(ok(listFixture(['src/a.rs', 'src/b.rs'])))
      .mockResolvedValue(failed('The repository is gone.'));
    const { user } = renderPage({
      gitReviewFiles,
      gitReviewRefresh: vi.fn().mockResolvedValue(ok({ review: reviewFixture(), moved: 0, outdated: 0, fileGone: 0 })),
    });
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await waitFor(() =>
      expect(toasts()).toContainEqual({ title: "Couldn't update the list of changes", message: 'The repository is gone.' }),
    );
    expect(screen.getByTestId('strip')).toHaveTextContent('s1: src/a.rs, src/b.rs');
    expect(screen.queryByText(/The filter couldn't be applied/)).not.toBeInTheDocument();
  });
});

describe('a review that cannot be opened', () => {
  const unreadable = { gitReviewGet: vi.fn().mockResolvedValue(failed('That review is gone.')) };

  it('can still be deleted, with the name it is listed by', async () => {
    const gitReviewDelete = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderPage({
      ...unreadable,
      gitReviewDelete,
      gitReviewList: vi.fn().mockResolvedValue(ok([summaryFixture({ id: 'r1', title: 'Agent run 3' })])),
    });
    await user.click(await screen.findByRole('button', { name: 'Delete review…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Delete “Agent run 3”?' });
    await user.click(within(dialog).getByRole('checkbox', { name: 'Also delete its conversations' }));
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    expect(gitReviewDelete).toHaveBeenCalledWith('r1', true);
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/));
  });

  it('is deleted without a name when the list does not know it, and says why when it cannot be', async () => {
    const { user } = renderPage({ ...unreadable, gitReviewDelete: vi.fn().mockResolvedValue(failed('The database is locked.')) });
    await user.click(await screen.findByRole('button', { name: 'Delete review…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Delete this review?' });
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }))).toEqual([
        { title: "Couldn't delete the review", message: 'The database is locked.' },
      ]),
    );
    expect(screen.getByRole('dialog', { name: 'Delete this review?' })).toBeInTheDocument();
    expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r1');
  });
});

describe('zoom', () => {
  const region = () => screen.queryByRole('region', { name: 'Map of the changed files' });

  it('starts at the strip, with the line under the columns showing how far the reader is', async () => {
    renderPage();
    await screen.findByTestId('strip');
    expect(region()).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Strip' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('progressbar', { name: 'Files viewed' })).toHaveAttribute('aria-valuetext', '0 of 3 viewed');
  });

  it('zooms out to the map and in again with ⌘- and ⌘=, itself, as keys of the page', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('-', mod);
    expect(useReviewViewStore.getState().zoom).toBe('map');
    expect(await screen.findByRole('region', { name: 'Map of the changed files' })).toBeInTheDocument();
    expect(screen.queryByTestId('strip')).not.toBeInTheDocument();
    press('=', mod);
    expect(await screen.findByTestId('strip')).toBeInTheDocument();
    press('=', mod);
    expect(useReviewViewStore.getState().zoom).toBe('focus');
    expect(mocks.handle).not.toHaveBeenCalled();
  });

  it('goes to the map and back with z, and back to the strip from focus with ⌘⇧0', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('z');
    expect(useReviewViewStore.getState().zoom).toBe('map');
    press('z');
    expect(useReviewViewStore.getState().zoom).toBe('strip');
    useReviewViewStore.getState().setZoom('focus');
    press(')', { ...mod, shiftKey: true, code: 'Digit0' });
    expect(useReviewViewStore.getState().zoom).toBe('strip');
  });

  it('changes the size of the code with ⌥⌘= and ⌥⌘-, and back with ⌥⌘0', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('≠', { ...mod, altKey: true, code: 'Equal' });
    expect(useReviewViewStore.getState().codePx).toBe(13);
    press('–', { ...mod, altKey: true, code: 'Minus' });
    press('–', { ...mod, altKey: true, code: 'Minus' });
    expect(useReviewViewStore.getState().codePx).toBe(12);
    press('º', { ...mod, altKey: true, code: 'Digit0' });
    expect(useReviewViewStore.getState().codePx).toBe(12.5);
  });

  it('moves between the levels from the line under the columns', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Map' }));
    expect(await screen.findByRole('region', { name: 'Map of the changed files' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Focus' }));
    expect(await screen.findByTestId('strip')).toBeInTheDocument();
    expect(useReviewViewStore.getState().zoom).toBe('focus');
  });

  it('shows every file on the map, and zooms into the one that is pressed, as the current column', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    await user.click(screen.getByRole('button', { name: 'Map' }));
    const map = await screen.findByRole('region', { name: 'Map of the changed files' });
    expect(within(map).getAllByRole('button', { name: /Zoom in$/ })).toHaveLength(3);
    await user.click(within(map).getByRole('button', { name: /src\/b\.rs.*Zoom in/ }));
    expect(await screen.findByTestId('strip')).toBeInTheDocument();
    expect(useReviewViewStore.getState()).toMatchObject({ zoom: 'strip', focusedPath: 'src/b.rs' });
  });

  it('zooms into a file chosen in the file list while the map is showing', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    act(() => useReviewViewStore.getState().setZoom('map'));
    const rail = await screen.findByRole('navigation', { name: 'Files in this review' });
    await user.click(within(rail).getByRole('button', { name: /README\.md/ }));
    expect(useReviewViewStore.getState()).toMatchObject({ zoom: 'strip', focusedPath: 'README.md' });
  });

  it('has the two screens’ switch in the toolbar, at the Reviewer', async () => {
    renderPage();
    await screen.findByTestId('strip');
    expect(within(toolbar()).getByRole('tab', { name: 'Reviewer', selected: true })).toBeInTheDocument();
    expect(within(toolbar()).getByRole('tab', { name: 'Explorer' })).toBeInTheDocument();
  });

  it('flips to Explorer with the repository, the file the reader is in and the line they picked', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    act(() => {
      useReviewViewStore.getState().setFocusedPath('src/b.rs');
      useReviewViewStore.getState().setSelection({ path: 'src/b.rs', side: 'head', startLine: 7, lineCount: 2 });
    });
    await user.click(within(toolbar()).getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where')).toHaveTextContent(
      `/explorer?root=${encodeURIComponent(ROOT)}&path=src%2Fb.rs&line=7`,
    );
  });
});

describe('arriving from Explorer', () => {
  const where = () => screen.getByTestId('where');
  const arriving = (api: Api = {}, search = `root=${encodeURIComponent(ROOT)}&path=src%2Fa.rs&line=3`) =>
    renderPage(
      {
        gitReviewList: vi.fn().mockResolvedValue(ok([])),
        gitReviewCreate: vi.fn().mockResolvedValue(ok(reviewFixture({ filesChanged: 2 }))),
        gitReviewDelete: vi.fn().mockResolvedValue(ok(null)),
        ...api,
      },
      `/review?${search}`,
    );

  it('makes a review of the uncommitted changes when there is none, and shows the file at its line', async () => {
    const { gitReviewCreate } = arriving();
    await screen.findByTestId('strip');
    expect(gitReviewCreate).toHaveBeenCalledWith(ROOT, { mode: 'uncommitted', untracked: true }, undefined);
    await waitFor(() => expect(mocks.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 3, 1));
    // The parameters are used up, so a reload does not move the reader again.
    await waitFor(() => expect(where()).toHaveTextContent(/^\/review\?review=r1$/));
  });

  it('opens the open review of the uncommitted changes that the repository already has', async () => {
    const existing = summaryFixture({ id: 'r1', state: 'open', comparison: { mode: 'uncommitted', untracked: false } });
    const { gitReviewCreate } = arriving({ gitReviewList: vi.fn().mockResolvedValue(ok([summaryFixture({ id: 'other', state: 'done' }), existing])) });
    await screen.findByTestId('strip');
    expect(gitReviewCreate).not.toHaveBeenCalled();
    await waitFor(() => expect(mocks.revealLines).toHaveBeenCalledWith('src/a.rs', 'head', 3, 1));
  });

  it('shows the file at its top when no line came with it', async () => {
    arriving({}, `root=${encodeURIComponent(ROOT)}&path=src%2Fb.rs`);
    await screen.findByTestId('strip');
    await waitFor(() => expect(mocks.scrollToPath).toHaveBeenCalledWith('src/b.rs', false));
    expect(useReviewViewStore.getState().focusedPath).toBe('src/b.rs');
  });

  it('says so when the file has no changes in the review', async () => {
    arriving({}, `root=${encodeURIComponent(ROOT)}&path=docs%2Fnone.md`);
    await screen.findByTestId('strip');
    await waitFor(() => expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['docs/none.md has no changes in this review']));
    expect(mocks.revealLines).not.toHaveBeenCalled();
  });

  it('says so when the round has no files at all, instead of waiting for one', async () => {
    arriving({ gitReviewFiles: vi.fn().mockResolvedValue(ok(listFixture([]))) });
    await waitFor(() => expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['src/a.rs has no changes in this review']));
    // The toast is said before the address is rewritten, and the page shows that a render later.
    await waitFor(() => expect(where()).toHaveTextContent(/^\/review\?review=r1$/));
    expect(mocks.revealLines).not.toHaveBeenCalled();
  });

  it('leaves no empty review behind when there is nothing to review, and shows the repository on the start screen', async () => {
    const { gitReviewDelete } = arriving({ gitReviewCreate: vi.fn().mockResolvedValue(ok(reviewFixture({ filesChanged: 0 }))) });
    await waitFor(() => expect(gitReviewDelete).toHaveBeenCalledWith('r1', false));
    await waitFor(() => expect(where()).toHaveTextContent(`/review?root=${encodeURIComponent(ROOT)}`));
    expect(await screen.findByRole('tab', { name: 'Uncommitted' })).toBeInTheDocument();
    expect(useToastStore.getState().toasts.map((toast) => toast.title)).toContain('There are no uncommitted changes');
  });

  it('shows the start screen with the folder when it is no repository', async () => {
    arriving({ gitReviewOpenRepository: vi.fn().mockResolvedValue(failed('This folder is not inside a git repository.')) });
    await waitFor(() => expect(where()).toHaveTextContent(`/review?root=${encodeURIComponent(ROOT)}`));
    expect(screen.queryByTestId('strip')).not.toBeInTheDocument();
  });
});

describe('Edit mode', () => {
  const editToggle = () => within(toolbar()).getByRole('button', { name: /^Edit/ });
  const staleReview = () => reviewFixture({ staleness: { stale: true, headMoved: false, filesChanged: true, newCommits: null } });
  const refreshed = (review: Wire.GitReviewDto) => vi.fn().mockResolvedValue(ok({ review, moved: 0, outdated: 0, fileGone: 0 }));
  const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

  it('has a toggle in the toolbar, and turns on from it', async () => {
    const { user } = renderPage();
    await screen.findByTestId('strip');
    expect(editToggle()).toHaveAttribute('aria-pressed', 'false');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    expect(editToggle()).toHaveAttribute('aria-pressed', 'true');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(false));
  });

  it('is off, with the reason, for a review of commits and a review of the index', async () => {
    const commits = reviewFixture();
    const { unmount } = renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok({ ...commits, snapshot: { ...commits.snapshot, headKind: 'commit' } })),
    });
    await screen.findByTestId('strip');
    expect(editToggle()).toBeDisabled();
    expect(editToggle()).toHaveAttribute('title', 'This review compares commits, which are history');
    unmount();
    renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok({ ...commits, snapshot: { ...commits.snapshot, headKind: 'index' } })),
    });
    await screen.findByTestId('strip');
    expect(editToggle()).toHaveAttribute('title', 'Staged changes are read from the index');
  });

  it('turns on and off with ⌘E, and from the palette, which has it', async () => {
    renderPage();
    await screen.findByTestId('strip');
    press('e', mod);
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    press('e', mod);
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(false));
    const command = [...usePaletteCommandsStore.getState().commands.values()].find((entry) => entry.label === 'Toggle Edit mode');
    expect(command).toMatchObject({ enabled: true, shortcut: '⌘E' });
    await act(async () => command?.run());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
  });

  it('has no palette command to turn on before there is a review to edit', () => {
    renderPage({}, '/review');
    const command = [...usePaletteCommandsStore.getState().commands.values()].find((entry) => entry.label === 'Toggle Edit mode');
    expect(command?.enabled).toBe(false);
  });

  it('reads the round again first when it is out of date, so what is edited is what is on disk', async () => {
    const fresh = reviewFixture({ latestSequence: 2, snapshot: { ...reviewFixture().snapshot, id: 's2', sequence: 2 } });
    const gitReviewGet = vi.fn().mockResolvedValueOnce(ok(staleReview())).mockResolvedValue(ok(fresh));
    const gitReviewRefresh = refreshed(fresh);
    // Each round's list names its round, as the backend's does.
    const gitReviewFiles = vi.fn((_review: string, snapshotId: string) => Promise.resolve(ok(listFixture(['src/a.rs'], { snapshotId }))));
    const { user } = renderPage({ gitReviewGet, gitReviewRefresh, gitReviewFiles });
    await screen.findByTestId('strip');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    expect(gitReviewRefresh).toHaveBeenCalledOnce();
    await waitFor(() => expect(screen.getByTestId('strip')).toHaveTextContent('s2:'));
  });

  it('stays out of Edit, and says so, when the round could not be read again', async () => {
    const { user } = renderPage({
      gitReviewGet: vi.fn().mockResolvedValue(ok(staleReview())),
      gitReviewRefresh: vi.fn().mockResolvedValue(failed('The repository is gone.')),
    });
    await screen.findByTestId('strip');
    await user.click(editToggle());
    await waitFor(() => expect(toasts()).toContainEqual({ title: "Couldn't refresh the review", message: 'The repository is gone.' }));
    expect(useEditViewStore.getState().editing).toBe(false);
  });

  it('says what the stale banner means while Edit holds saved work', async () => {
    const stale = staleReview();
    const { user } = renderPage({ gitReviewGet: vi.fn().mockResolvedValue(ok(stale)), gitReviewRefresh: refreshed(stale) });
    await screen.findByTestId('strip');
    expect(screen.getByText('What you are reading stays as it is until you refresh.')).toBeInTheDocument();
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    expect(screen.getByText('What you are reading stays as it is until you refresh.')).toBeInTheDocument();
    act(() => useEditViewStore.getState().noteSaved('src/a.rs'));
    expect(screen.getByText('Your saved edits join the review when you leave Edit or refresh.')).toBeInTheDocument();
  });

  it('reads the round again when it is left after something was saved, so the diff and the comments catch up', async () => {
    const gitReviewRefresh = refreshed(reviewFixture());
    const { user } = renderPage({ gitReviewRefresh });
    await screen.findByTestId('strip');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    act(() => useEditViewStore.getState().noteSaved('src/a.rs'));
    await user.click(editToggle());
    await waitFor(() => expect(gitReviewRefresh).toHaveBeenCalledWith('r1'));
    expect(useEditViewStore.getState()).toMatchObject({ editing: false, saved: [] });
  });

  it('leaves without a refresh when nothing was saved', async () => {
    const gitReviewRefresh = refreshed(reviewFixture());
    const { user } = renderPage({ gitReviewRefresh });
    await screen.findByTestId('strip');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(false));
    expect(gitReviewRefresh).not.toHaveBeenCalled();
  });

  it('asks before unsaved work is lost, and stays in Edit if the reader cancels', async () => {
    fileOnDisk(ROOT, 'src/a.rs', 'one\n');
    const { user } = renderPage();
    await screen.findByTestId('strip');
    await user.click(editToggle());
    await waitFor(() => expect(useEditViewStore.getState().editing).toBe(true));
    fileEdit.guardAnswer = false;
    act(() => typedInto(ROOT, 'src/a.rs', 'two\n'));
    expect(editToggle()).toHaveTextContent('(unsaved)');
    await user.click(editToggle());
    await waitFor(() => expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]));
    expect(useEditViewStore.getState().editing).toBe(true);
  });

  it('shows the dot on a file in the list while it has text that is not saved', async () => {
    fileOnDisk(ROOT, 'src/b.rs', 'one\n');
    renderPage();
    const rail = await screen.findByRole('navigation', { name: 'Files in this review' });
    act(() => typedInto(ROOT, 'src/b.rs', 'two\n'));
    expect(within(rail).getByRole('button', { name: 'src/b.rs, modified, unsaved edits' })).toBeInTheDocument();
  });

  it('sets Edit aside with the review: a new review starts in Review', async () => {
    useEditViewStore.getState().begin();
    renderPage();
    await screen.findByTestId('strip');
    expect(useEditViewStore.getState().editing).toBe(false);
  });
});
