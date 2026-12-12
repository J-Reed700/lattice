import type { ReactNode } from 'react';

import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import { codeTangentState, resetCodeTangents, tangentFixture } from '../../__tests__/codeTangentsMock';
import { anchorFixture, commentFixture, discussionFixture } from '../../__tests__/discussionFixtures';
import { fileEdit, fileOnDisk, fileRefused, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { fileFixture, ROOT } from '../../__tests__/fixtures';
import { lineStats } from '../../model/format';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useEditViewStore } from '../../stores/editViewStore';
import { explorerLink, FileColumn, type FileColumnProps } from '../FileColumn';

const state = vi.hoisted(() => ({
  query: {} as Record<string, unknown>,
  calls: [] as Array<Record<string, unknown>>,
  /** What the interdiff reads answer, and what they were asked for. */
  interdiff: {} as Record<string, unknown>,
  interdiffCalls: [] as Array<Record<string, unknown>>,
  navigate: vi.fn(),
  refetch: vi.fn(),
  /** Draw the content of the blocks the diff is given, as the diff view does. */
  renderBlocks: false,
}));

vi.mock('../../api/queries', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/queries')>()),
  useFileDiff: (args: Record<string, unknown>) => {
    state.calls.push(args);
    return state.query;
  },
}));

// The interdiff is read through the backend; everything else of the discussions' hooks is real.
vi.mock('../../api/discussions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/discussions')>()),
  useInterdiff: (args: Record<string, unknown>) => {
    state.interdiffCalls.push(args);
    return state.interdiff;
  },
}));

// What the diff view shows is its own tests'; here it is enough to see what it was given.
vi.mock('../DiffView', () => ({
  DiffView: (props: {
    path: string;
    wholeFile: boolean;
    mode: string;
    base: string | null;
    head: string | null;
    selection: unknown;
    blocks?: Array<{ key: string; content: ReactNode }>;
    reveal?: string | null;
    floating?: { node: ReactNode } | null;
    edit?: unknown;
    onAdd?: (target: { path: string; side: 'base' | 'head'; startLine: number; lineCount: number }) => void;
  }) => (
    <div
      data-testid="diff"
      data-path={props.path}
      data-whole={String(props.wholeFile)}
      data-mode={props.mode}
      data-base={props.base ?? ''}
      data-head={props.head ?? ''}
      data-blocks={(props.blocks ?? []).map((block) => block.key).join(',')}
      data-composer={String((props.blocks?.find((block) => block.key === 'composer')?.content as { key?: string } | undefined)?.key ?? '')}
      data-picked={props.selection === null ? 'no' : 'yes'}
      data-reveal={props.reveal ?? ''}
      data-editable={props.edit ? 'yes' : 'no'}
    >
      {props.floating?.node}
      {state.renderBlocks && props.blocks?.map((block) => <div key={block.key}>{block.content}</div>)}
      {(['base', 'head'] as const).map((side) => (
        <button key={side} type="button" onClick={() => props.onAdd?.({ path: props.path, side, startLine: 2, lineCount: 1 })}>
          {`Add on ${side}`}
        </button>
      ))}
    </div>
  ),
}));

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));

vi.mock('react-router', async (importOriginal) => ({
  ...(await importOriginal<typeof import('react-router')>()),
  useNavigate: () => state.navigate,
}));

const side = (over: Partial<Wire.FileSideDto> = {}): Wire.FileSideDto => ({
  text: 'one\ntwo\n',
  binary: false,
  tooLarge: false,
  lossy: false,
  lfs: false,
  lineEnding: 'lf',
  lineCount: 2,
  size: 8,
  ...over,
});

const loaded = (over: Partial<Wire.FileDiffDto> = {}) => {
  state.query = {
    data: {
      path: 'src/a.rs',
      base: side(),
      head: side({ text: 'one\n2\n' }),
      diff: {
        changes: [{ old: { start: 2, count: 1 }, new: { start: 2, count: 1 }, inline: [] }],
        added: 3,
        removed: 1,
        whitespaceOnly: false,
      },
      ...over,
    },
    isPending: false,
    isError: false,
    error: null,
    refetch: state.refetch,
  };
};

function column(over: Partial<FileColumnProps> = {}) {
  const props: FileColumnProps = {
    file: fileFixture('src/a.rs', { added: 9, removed: 9 }),
    reviewId: 'r1',
    snapshotId: 's1',
    root: ROOT,
    round: { headKind: 'worktree', headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) },
    width: 760,
    collapsed: false,
    focused: false,
    mode: 'unified',
    wrap: false,
    options: { whitespace: 'ignoreTrailing', eol: 'normalize' },
    selection: null,
    onSelect: vi.fn(),
    onToggleViewed: vi.fn(),
    onToggleCollapse: vi.fn(),
    onResize: vi.fn(),
    onFocus: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const rendered = renderWithApi(
    <TooltipProvider>
      <FileColumn {...props} />
    </TooltipProvider>,
  );
  return { props, user, ...rendered };
}

const initialDiscussions = useDiscussionViewStore.getInitialState();
const initialEdit = useEditViewStore.getInitialState();

beforeEach(() => {
  state.renderBlocks = false;
  resetFileEdit();
  useEditViewStore.setState(initialEdit, true);
  state.calls.length = 0;
  state.interdiffCalls.length = 0;
  state.navigate.mockClear();
  state.refetch.mockClear();
  state.interdiff = { data: undefined, isPending: true, isError: false, error: null, refetch: state.refetch };
  useDiscussionViewStore.setState(initialDiscussions, true);
  resetCodeTangents();
  useToastStore.setState({ toasts: [] });
  loaded();
});

describe('FileColumn’s header', () => {
  it('names the path with the status and the lines changed, from the diff once it is read', () => {
    const { container } = column();
    expect(screen.getByRole('group', { name: 'src/a.rs, modified' })).toBeInTheDocument();
    expect(container.querySelector('.review-column__title')).toHaveAttribute('title', 'src/a.rs');
    // The directory gives way first; the name is its own element, so it never does.
    expect(screen.getByText('src/')).toBeInTheDocument();
    expect(screen.getByText('a.rs')).toBeInTheDocument();
    expect(screen.getByRole('img', { name: 'Modified' })).toHaveTextContent('M');
    expect(screen.getByText(lineStats(3, 1))).toBeInTheDocument();
  });

  it('falls back to the file list’s counts while the diff loads, and shows none while they are unknown', () => {
    state.query = { data: undefined, isPending: true, isError: false, error: null, refetch: state.refetch };
    const { unmount } = column({ file: fileFixture('src/a.rs', { added: 9, removed: 2 }) });
    expect(screen.getByText(lineStats(9, 2))).toBeInTheDocument();
    expect(screen.getByText('Loading…')).toBeInTheDocument();
    unmount();
    column({ file: fileFixture('src/a.rs', { added: null, removed: null }) });
    expect(screen.queryByText(/^\+/)).toBeNull();
  });

  it('shows a rename as old → new, with its similarity, and both paths in the title', () => {
    column({ file: fileFixture('src/new.rs', { status: 'renamed', oldPath: 'src/old.rs', similarity: 87 }) });
    expect(screen.getByTitle('src/old.rs → src/new.rs')).toHaveTextContent('src/old.rs');
    expect(screen.getByTitle('src/old.rs → src/new.rs')).toHaveTextContent('src/new.rs');
    expect(screen.getByText('87%')).toBeInTheDocument();
    expect(screen.getByRole('img', { name: 'Renamed' })).toHaveTextContent('R');
  });

  it('says which side an added or a deleted file shows', () => {
    const { unmount } = column({ file: fileFixture('new.rs', { status: 'added' }) });
    expect(screen.getByText('New file')).toHaveAttribute('title', 'Only the new version is shown');
    unmount();
    column({ file: fileFixture('gone.rs', { status: 'deleted' }) });
    expect(screen.getByText('Deleted file')).toHaveAttribute('title', 'Only the old version is shown');
  });

  it('flags a generated file, a changed mode, a lossy text and a file changed since it was viewed', () => {
    loaded({ head: side({ lossy: true }) });
    column({
      file: fileFixture('src/a.rs', { generated: 'lockfile', oldMode: '100644', newMode: '100755', viewed: 'changedSince' }),
    });
    expect(screen.getByText('Generated')).toHaveAttribute('title', 'A generated file: lockfile');
    expect(screen.getByText('Mode 100755')).toHaveAttribute('title', 'File mode 100644 → 100755');
    expect(screen.getByText('Lossy')).toBeInTheDocument();
    expect(screen.getByText('Changed since viewed')).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: 'Viewed: src/a.rs' })).not.toBeChecked();
  });

  it('has a viewed checkbox that is checked once viewed, and tells the strip when it is pressed', async () => {
    const { props, user } = column({ file: fileFixture('src/a.rs', { viewed: 'yes' }) });
    const box = screen.getByRole('checkbox', { name: 'Viewed: src/a.rs' });
    expect(box).toBeChecked();
    await user.click(box);
    expect(props.onToggleViewed).toHaveBeenCalledTimes(1);
  });

  it('marks the focused column, and tells the strip when the reader works in it', async () => {
    const { props, user } = column({ focused: true });
    expect(screen.getByRole('group', { name: 'src/a.rs, modified' })).toHaveAttribute('data-focused', 'true');
    await user.click(screen.getByTestId('diff'));
    expect(props.onFocus).toHaveBeenCalled();
  });
});

describe('FileColumn’s menu', () => {
  const choose = async (user: ReturnType<typeof userEvent.setup>, name: string) => {
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await user.click(await screen.findByRole('menuitem', { name }));
  };

  it('copies the path', async () => {
    const { user } = column();
    // After the test user is set up, which puts a clipboard of its own in the same place.
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    await choose(user, 'Copy path');
    expect(writeText).toHaveBeenCalledWith('src/a.rs');
  });

  it('opens the repository in Explorer at the file', async () => {
    const { user } = column();
    await choose(user, 'Open in Explorer');
    expect(state.navigate).toHaveBeenCalledWith(`/explorer?root=${encodeURIComponent(ROOT)}&path=src%2Fa.rs`);
  });

  it('links a deleted file to the repository alone, since there is no file to show', () => {
    expect(explorerLink(ROOT, fileFixture('src/gone.rs', { status: 'deleted' }))).toBe(
      `/explorer?root=${encodeURIComponent(ROOT)}`
    );
    expect(explorerLink(ROOT, fileFixture('src/new name.rs', { status: 'renamed', oldPath: 'src/old.rs' }))).toBe(
      `/explorer?root=${encodeURIComponent(ROOT)}&path=src%2Fnew+name.rs`
    );
  });

  it('cannot open Explorer for a review that has no folder', async () => {
    const { user } = column({ root: null });
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    expect(await screen.findByRole('menuitem', { name: 'Open in Explorer' })).toBeDisabled();
  });

  it('collapses the column', async () => {
    const { props, user } = column();
    await choose(user, 'Collapse column');
    expect(props.onToggleCollapse).toHaveBeenCalledTimes(1);
  });

  it('shows the whole file, and folds it again', async () => {
    const { user } = column();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'false');
    await choose(user, 'Show whole file');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'true');
    await choose(user, 'Fold unchanged lines');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'false');
  });

  it('has no whole file to show for an added file', async () => {
    const { user } = column({ file: fileFixture('src/a.rs', { status: 'added' }) });
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    expect(await screen.findByRole('menuitem', { name: 'Show whole file' })).toBeDisabled();
  });
});

describe('FileColumn’s body', () => {
  it('reads the diff with the review, the round, the path and the whitespace setting', () => {
    column({ options: { whitespace: 'ignoreAll', eol: 'exact' } });
    expect(state.calls.at(-1)).toEqual({
      reviewId: 'r1',
      snapshotId: 's1',
      path: 'src/a.rs',
      options: { whitespace: 'ignoreAll', eol: 'exact' },
      extended: false,
      enabled: true,
    });
    expect(screen.getByTestId('diff')).toHaveAttribute('data-mode', 'unified');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-base', 'one\ntwo\n');
  });

  it('says so when the diff cannot be read, and reads it again on request', async () => {
    state.query = { data: undefined, isPending: false, isError: true, error: new Error('The repository moved.'), refetch: state.refetch };
    const { user } = column();
    expect(screen.getByRole('alert')).toHaveTextContent('The repository moved.');
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(state.refetch).toHaveBeenCalledTimes(1);
  });

  it('shows a binary file as sizes and blobs, not as text', () => {
    loaded({ base: side({ text: null, binary: true, size: 2048 }), head: side({ text: null, binary: true, size: 4096 }) });
    column({ file: fileFixture('logo.png', { binary: true, oldBlob: 'a'.repeat(40), newBlob: 'b'.repeat(40) }) });
    expect(screen.getByText('Binary file')).toBeInTheDocument();
    expect(screen.getByText(`Old: 2 KB · ${'a'.repeat(10)}`)).toBeInTheDocument();
    expect(screen.getByText(`New: 4 KB · ${'b'.repeat(10)}`)).toBeInTheDocument();
    expect(screen.queryByTestId('diff')).toBeNull();
    expect(screen.getByText('Binary')).toBeInTheDocument();
  });

  it('offers to load a file that is too large, once', async () => {
    loaded({ head: side({ text: null, tooLarge: true, size: 3_000_000 }) });
    const { user } = column();
    expect(screen.getByText('Too large to diff')).toBeInTheDocument();
    expect(state.calls.at(-1)).toMatchObject({ extended: false });
    await user.click(screen.getByRole('button', { name: 'Load anyway' }));
    expect(state.calls.at(-1)).toMatchObject({ extended: true });

    // Still too large with the bigger limit: no second offer.
    expect(screen.queryByRole('button', { name: 'Load anyway' })).toBeNull();
    expect(screen.getByText('Too large even to load in full.')).toBeInTheDocument();
  });

  it('shows a Git LFS file as a card, and its pointer text when asked', async () => {
    loaded({ base: side({ lfs: true }), head: side({ lfs: true }) });
    const { user } = column();
    expect(screen.getByText('Stored with Git LFS')).toBeInTheDocument();
    expect(screen.getByText('LFS')).toBeInTheDocument();
    expect(screen.queryByTestId('diff')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Show the pointer text' }));
    expect(screen.getByTestId('diff')).toBeInTheDocument();
  });

  it('shows a submodule as its two commits, and reads no diff for it', () => {
    column({ file: fileFixture('vendor/lib', { status: 'submodule', oldBlob: 'a'.repeat(40), newBlob: 'b'.repeat(40) }) });
    expect(screen.getByText('Submodule')).toBeInTheDocument();
    expect(screen.getByText(`${'a'.repeat(10)} → ${'b'.repeat(10)}`)).toBeInTheDocument();
    expect(state.calls.at(-1)).toMatchObject({ enabled: false });
  });

  it('says what a diff with no changes means', () => {
    loaded({ base: side({ text: 'a\n' }), head: side({ text: 'a\n' }), diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } });
    const { unmount } = column();
    expect(screen.getByText('No changes to the text.')).toBeInTheDocument();
    unmount();

    loaded({ base: side({ text: 'a\n' }), head: side({ text: 'a \n' }), diff: { changes: [], added: 0, removed: 0, whitespaceOnly: true } });
    const whitespace = column();
    expect(screen.getByText('Only whitespace differs, which the whitespace setting ignores.')).toBeInTheDocument();
    whitespace.unmount();

    loaded({ base: side({ text: 'a\n', lineEnding: 'crlf' }), head: side({ text: 'a\n' }), diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } });
    const endings = column();
    expect(screen.getByText('Only the line endings changed: CRLF → LF.')).toBeInTheDocument();
    endings.unmount();

    loaded({ base: side({ text: 'a\n' }), head: side({ text: 'a\n' }), diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false } });
    column({ file: fileFixture('run.sh', { oldMode: '100644', newMode: '100755' }) });
    expect(screen.getByText('File mode 100644 → 100755.')).toBeInTheDocument();
  });
});

describe('what the reader chose in a FileColumn', () => {
  it('is reported as it is chosen, and is where a column mounted again starts from', async () => {
    loaded({ head: side({ text: null, tooLarge: true, size: 3_000_000 }) });
    const onChoices = vi.fn();
    const { user, unmount } = column({ onChoices });
    await user.click(screen.getByRole('button', { name: 'Load anyway' }));
    expect(onChoices).toHaveBeenLastCalledWith({ extended: true, wholeFile: false, pointer: false, since: null });
    unmount();

    state.calls.length = 0;
    column({ choices: { extended: true, wholeFile: false, pointer: false, since: null } });
    expect(state.calls.at(-1)).toMatchObject({ extended: true });
    expect(screen.queryByRole('button', { name: 'Load anyway' })).toBeNull();
  });

  it('is about one round’s text: a column that outlives a refresh starts the next round without it', async () => {
    loaded({ head: side({ text: null, tooLarge: true, size: 3_000_000 }) });
    const { user, rerender, props } = column();
    await user.click(screen.getByRole('button', { name: 'Load anyway' }));
    expect(state.calls.at(-1)).toMatchObject({ snapshotId: 's1', extended: true });

    rerender(
      <TooltipProvider>
        <FileColumn {...props} snapshotId="s2" />
      </TooltipProvider>,
    );
    expect(state.calls.at(-1)).toMatchObject({ snapshotId: 's2', extended: false });
    expect(screen.getByRole('button', { name: 'Load anyway' })).toBeInTheDocument();
  });

  it('includes showing the whole file and an LFS file’s pointer text', async () => {
    loaded({ base: side({ lfs: true }), head: side({ lfs: true }) });
    column({ choices: { extended: false, wholeFile: true, pointer: true, since: null } });
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'true');
  });
});

describe('a FileColumn the strip is moving past', () => {
  it('reads no diff until the strip says it may', () => {
    column({ load: false });
    expect(state.calls.at(-1)).toMatchObject({ enabled: false });
  });
});

describe('a collapsed FileColumn', () => {
  it('is a tab with the file’s name, reads no diff, and opens when pressed', async () => {
    const { props, user } = column({ collapsed: true, width: 36 });
    expect(state.calls.at(-1)).toMatchObject({ enabled: false });
    expect(screen.queryByTestId('diff')).toBeNull();
    const tab = screen.getByRole('button', { name: 'Expand src/a.rs' });
    expect(tab).toHaveTextContent('a.rs');
    expect(screen.getByRole('group', { name: 'src/a.rs, modified' })).toHaveStyle({ width: '36px' });
    await user.click(tab);
    expect(props.onToggleCollapse).toHaveBeenCalledTimes(1);
  });

  it('is marked when it is the current column, and tells the strip when focus reaches it', async () => {
    const { props, user } = column({ collapsed: true, width: 36, focused: true });
    const group = screen.getByRole('group', { name: 'src/a.rs, modified' });
    expect(group).toHaveAttribute('data-path', 'src/a.rs');
    expect(group).toHaveAttribute('data-focused', 'true');
    await user.tab();
    expect(props.onFocus).toHaveBeenCalled();
  });
});

describe('FileColumn’s edge', () => {
  it('is a separator that reports a dragged width and takes the arrow keys', async () => {
    const { props, user } = column();
    const edge = screen.getByRole('separator', { name: 'Width of src/a.rs' });
    expect(edge).toHaveAttribute('aria-valuenow', '760');
    expect(edge).toHaveAttribute('aria-valuemin', '420');
    expect(edge).toHaveAttribute('aria-valuemax', '2400');
    edge.focus();
    await user.keyboard('{ArrowRight}');
    expect(props.onResize).toHaveBeenLastCalledWith(840, true);
    await user.keyboard('{ArrowLeft}');
    expect(props.onResize).toHaveBeenLastCalledWith(680, true);
  });
});

describe('FileColumn’s discussions', () => {
  const blocks = () => screen.getByTestId('diff').getAttribute('data-blocks');
  const resolved = discussionFixture({ id: 'done', state: 'resolved', anchor: anchorFixture({ startLine: 9, lineCount: 1 }) });

  it('hands the diff a block for each discussion that is still on its lines', () => {
    column({ discussions: [discussionFixture({ id: 'd1' }), discussionFixture({ id: 'd2', anchorStatus: 'moved' })] });
    expect(blocks()).toBe('d1,d2');
  });

  it('leaves the outdated ones to a band at the top of the column, folded', async () => {
    const old = discussionFixture({ id: 'old', anchorStatus: 'outdated', quoted: ['the old line'] });
    const { user } = column({ discussions: [discussionFixture({ id: 'd1' }), old] });
    expect(blocks()).toBe('d1');
    const toggle = screen.getByRole('button', { name: 'Outdated (1)' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await user.click(toggle);
    expect(screen.getByRole('button', { name: 'Outdated (1)' })).toHaveAttribute('aria-expanded', 'true');
    expect(await screen.findByLabelText('The lines it was written on')).toHaveTextContent('the old line');
    expect(useDiscussionViewStore.getState().bands).toEqual({ 'src/a.rs': true });
  });

  it('has no band without outdated discussions', () => {
    column({ discussions: [discussionFixture()] });
    expect(screen.queryByRole('region', { name: 'Outdated discussions' })).toBeNull();
  });

  it('keeps the resolved ones, folded, until Hide resolved takes them away', () => {
    const { unmount } = column({ discussions: [resolved] });
    expect(blocks()).toBe('done');
    unmount();
    useDiscussionViewStore.setState({ hideResolved: true });
    column({ discussions: [resolved] });
    expect(blocks()).toBe('');
  });

  it('adds the composer where one is open on this file, and not for another file’s', () => {
    useDiscussionViewStore.setState({ composer: { path: 'src/other.rs', side: 'head', startLine: 3, lineCount: 1 } });
    const { unmount } = column();
    expect(blocks()).toBe('');
    unmount();
    useDiscussionViewStore.setState({ composer: { path: 'src/a.rs', side: 'head', startLine: 3, lineCount: 1 } });
    column({ discussions: [discussionFixture({ id: 'd1' })] });
    expect(blocks()).toBe('d1,composer');
  });

  it('starts a discussion from the "+" on a line, except on the old version of a copy, which is its source’s', async () => {
    const { user } = column({ file: fileFixture('src/copy.rs', { status: 'copied', oldPath: 'src/a.rs' }) });
    await user.click(screen.getByRole('button', { name: 'Add on base' }));
    expect(useDiscussionViewStore.getState().composer).toBeNull();
    expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(['Those lines are of the file this was copied from']);
    await user.click(screen.getByRole('button', { name: 'Add on head' }));
    expect(useDiscussionViewStore.getState().composer).toEqual({ path: 'src/copy.rs', side: 'head', startLine: 2, lineCount: 1 });
  });

  it('gives the composer of other lines a new start, so what was begun for the last ones is not carried to them', () => {
    const lines = (startLine: number) => ({ path: 'src/a.rs', side: 'head' as const, startLine, lineCount: 1 });
    useDiscussionViewStore.setState({ composer: lines(3) });
    column();
    const first = screen.getByTestId('diff').getAttribute('data-composer');
    expect(first).not.toBe('');
    act(() => useDiscussionViewStore.setState({ composer: lines(9) }));
    const second = screen.getByTestId('diff').getAttribute('data-composer');
    expect(second).not.toBe('');
    expect(second).not.toBe(first);
  });

  it('counts the open discussions in the header', () => {
    column({ file: fileFixture('src/a.rs', { openDiscussions: 3 }) });
    expect(screen.getByRole('img', { name: '3 open discussions' })).toHaveTextContent('3');
  });

  it('has no count for a file with no open discussion', () => {
    column();
    expect(screen.queryByRole('img', { name: /open discussion/ })).toBeNull();
  });
});

describe('FileColumn comparing with another round', () => {
  const choose = async (user: ReturnType<typeof userEvent.setup>, name: string) => {
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await user.click(await screen.findByRole('menuitem', { name }));
  };
  const since = (text: string) => ({
    data: {
      path: 'src/a.rs',
      base: side({ text }),
      head: side({ text: 'now\n' }),
      diff: { changes: [{ old: { start: 1, count: 1 }, new: { start: 1, count: 1 }, inline: [] }], added: 7, removed: 5, whitespaceOnly: false },
    },
    isPending: false,
    isError: false,
    error: null,
    refetch: state.refetch,
  });

  it('offers each earlier round, and none for the latest', async () => {
    const { user } = column({ latestRound: 3 });
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    expect(await screen.findByRole('menuitem', { name: 'Compare with round 1' })).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Compare with round 2' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Compare with round 3' })).toBeNull();
    expect(screen.queryByRole('menuitem', { name: 'Back to this round' })).toBeNull();
  });

  it('offers nothing when there is no earlier round to compare with', async () => {
    const { user, unmount } = column();
    await user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await screen.findByRole('menuitem', { name: 'Copy path' });
    expect(screen.queryByRole('menuitem', { name: /Compare with round/ })).toBeNull();
    unmount();
    const one = column({ latestRound: 1 });
    await one.user.click(screen.getByRole('button', { name: 'Actions for src/a.rs' }));
    await screen.findByRole('menuitem', { name: 'Copy path' });
    expect(screen.queryByRole('menuitem', { name: /Compare with round/ })).toBeNull();
  });

  it('reads the file’s change since that round, and draws it in place of the round’s own diff, labelled', async () => {
    state.interdiff = since('before\n');
    const onChoices = vi.fn();
    const { user } = column({ latestRound: 3, onChoices });
    expect(state.interdiffCalls.at(-1)).toMatchObject({ enabled: false });
    await choose(user, 'Compare with round 2');
    expect(onChoices).toHaveBeenLastCalledWith({ extended: false, wholeFile: false, pointer: false, since: 2 });
    expect(state.interdiffCalls.at(-1)).toEqual({
      reviewId: 'r1',
      path: 'src/a.rs',
      fromSequence: 2,
      latestSequence: 3,
      options: { whitespace: 'ignoreTrailing', eol: 'normalize' },
      extended: false,
      enabled: true,
    });
    expect(screen.getByText('Changes since round 2')).toBeInTheDocument();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-base', 'before\n');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-head', 'now\n');
    // The header counts what the diff on screen changed.
    expect(screen.getByText(lineStats(7, 5))).toBeInTheDocument();
  });

  it('reads it with the whitespace setting of the column, and past the size limit once the reader said to', async () => {
    const large = since('before\n');
    state.interdiff = { ...large, data: { ...large.data, head: side({ text: null, tooLarge: true, size: 3_000_000 }) } };
    const options = { whitespace: 'ignoreAll', eol: 'exact' } as const;
    const { user } = column({ latestRound: 3, options, choices: { extended: false, wholeFile: false, pointer: false, since: 1 } });
    expect(state.interdiffCalls.at(-1)).toMatchObject({ options, extended: false, enabled: true });
    await user.click(screen.getByRole('button', { name: 'Load anyway' }));
    expect(state.interdiffCalls.at(-1)).toMatchObject({ options, extended: true });
  });

  it('draws no discussions and no pick over a comparison, whose lines are not the round’s', async () => {
    state.interdiff = since('before\n');
    const { user } = column({
      latestRound: 3,
      discussions: [discussionFixture({ id: 'd1' })],
      selection: { path: 'src/a.rs', side: 'head', startLine: 1, lineCount: 1 },
    });
    expect(screen.getByTestId('diff')).toHaveAttribute('data-blocks', 'd1');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-picked', 'yes');
    await choose(user, 'Compare with round 1');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-blocks', '');
    expect(screen.getByTestId('diff')).toHaveAttribute('data-picked', 'no');
  });

  it('goes back to the round’s own diff, from the label or from the menu', async () => {
    state.interdiff = since('before\n');
    const { user } = column({ latestRound: 3 });
    await choose(user, 'Compare with round 1');
    await user.click(screen.getByRole('button', { name: 'Back to this round' }));
    expect(screen.queryByText('Changes since round 1')).toBeNull();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-base', 'one\ntwo\n');

    await choose(user, 'Compare with round 2');
    await choose(user, 'Back to this round');
    expect(screen.queryByText('Changes since round 2')).toBeNull();
    expect(state.interdiffCalls.at(-1)).toMatchObject({ enabled: false });
  });

  it('says so when the file has not changed since that round', async () => {
    state.interdiff = {
      ...since('now\n'),
      data: { ...since('now\n').data, diff: { changes: [], added: 0, removed: 0, whitespaceOnly: false }, base: side({ text: 'now\n' }), head: side({ text: 'now\n' }) },
    };
    const { user } = column({ latestRound: 2 });
    await choose(user, 'Compare with round 1');
    expect(screen.getByText('This file has not changed since round 1.')).toBeInTheDocument();
  });

  it('says so when the comparison cannot be read, and reads it again on request', async () => {
    state.interdiff = { data: undefined, isPending: false, isError: true, error: new Error('Round 1 is gone.'), refetch: state.refetch };
    const { user } = column({ latestRound: 2 });
    await choose(user, 'Compare with round 1');
    expect(screen.getByRole('alert')).toHaveTextContent('Round 1 is gone.');
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(state.refetch).toHaveBeenCalledTimes(1);
  });

  it('says in the backend\'s words when an earlier version of a file on disk was not kept', async () => {
    const wasNotKept = "Round 1's version of src/a.rs wasn't kept, so it can't be compared with the latest round.";
    state.interdiff = { data: undefined, isPending: false, isError: true, error: new Error(wasNotKept), refetch: state.refetch };
    const { user } = column({ latestRound: 2 });
    await choose(user, 'Compare with round 1');
    expect(screen.getByRole('alert')).toHaveTextContent(wasNotKept);
  });

  it('starts in the comparison a column mounted again was in', () => {
    state.interdiff = since('before\n');
    column({ latestRound: 3, choices: { extended: false, wholeFile: false, pointer: false, since: 1 } });
    expect(screen.getByText('Changes since round 1')).toBeInTheDocument();
    expect(state.interdiffCalls.at(-1)).toMatchObject({ fromSequence: 1, enabled: true });
  });

  it('forgets a comparison with a round that is no earlier than the latest', () => {
    state.interdiff = since('before\n');
    column({ latestRound: 2, choices: { extended: false, wholeFile: false, pointer: false, since: 2 } });
    expect(screen.queryByText(/Changes since round/)).toBeNull();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-base', 'one\ntwo\n');
  });
});

describe('FileColumn’s tangents', () => {
  const blocks = () => screen.getByTestId('diff').getAttribute('data-blocks');

  it('hands the diff a block for each tangent that belongs in the round, after the discussions, and counts them in the header', () => {
    codeTangentState.byPath.set('src/a.rs', [
      tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: '2' }),
      // Asked about some other version of the file.
      tangentFixture('t2', { revision: 'c'.repeat(40) }),
    ]);
    column({ discussions: [discussionFixture({ id: 'd1' })] });
    expect(blocks()).toBe('d1,t1');
    expect(screen.getByRole('img', { name: '1 tangent' })).toHaveTextContent('1');
  });

  it('leaves out a tangent on the files on disk whose lines have changed since it was asked', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: 'what the line used to say' })]);
    column();
    expect(blocks()).toBe('');
    expect(screen.queryByRole('img', { name: /tangent/ })).toBeNull();
  });

  it('has none of the file’s tangents where there is no folder to read them in', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: '2' })]);
    column({ root: null });
    expect(blocks()).toBe('');
  });

  it('has the diff scroll to a tangent that was asked for, once its block is there, and to none that is not this file’s', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { startLine: 2, lineCount: 1, excerpt: '2' })]);
    useDiscussionViewStore.setState({ reveal: 't1' });
    const { unmount } = column();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-reveal', 't1');
    unmount();
    useDiscussionViewStore.setState({ reveal: 'elsewhere' });
    column();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-reveal', '');
  });
});

describe('FileColumn’s bar on picked lines', () => {
  const picked = { path: 'src/a.rs', side: 'head' as const, startLine: 2, lineCount: 1 };

  it('floats against the lines picked in this column, and reports the action chosen', async () => {
    const onAction = vi.fn();
    const { user } = column({ selection: picked, onAction });
    expect(screen.getByRole('toolbar', { name: 'Actions for line 2' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    expect(onAction).toHaveBeenCalledWith('ask');
  });

  it('is not there for lines picked in another column, or without the strip to act on them', () => {
    const { unmount } = column({ selection: { ...picked, path: 'src/other.rs' }, onAction: vi.fn() });
    expect(screen.queryByRole('toolbar')).toBeNull();
    unmount();
    const { unmount: second } = column({ selection: picked });
    expect(screen.queryByRole('toolbar')).toBeNull();
    second();
  });

  it('gives way to the composer while a comment is being written on the lines', () => {
    useDiscussionViewStore.setState({ composer: picked });
    column({ selection: picked, onAction: vi.fn() });
    expect(screen.queryByRole('toolbar')).toBeNull();
  });

  it('turns into the question box once Ask is chosen, anchored to the lines as they were read', () => {
    useDiscussionViewStore.setState({ asking: picked });
    column({ selection: picked, onAction: vi.fn() });
    expect(screen.getByRole('dialog', { name: 'Ask a tangent' })).toBeInTheDocument();
    expect(screen.queryByRole('toolbar')).toBeNull();
    expect(codeTangentState.asked[0]).toEqual({
      root: ROOT,
      path: 'src/a.rs',
      startLine: 2,
      lineCount: 1,
      revision: null,
      excerpt: '2',
      surface: 'review',
      reviewId: 'r1',
    });
  });

  it('shows the tangent that was asked open under the lines, takes the pick away and closes the box', async () => {
    useDiscussionViewStore.setState({ asking: picked });
    const onSelect = vi.fn();
    const { user } = column({ selection: picked, onAction: vi.fn(), onSelect });
    await user.click(screen.getByRole('button', { name: 'Send question' }));
    expect(useDiscussionViewStore.getState()).toMatchObject({
      asking: null,
      folds: { new: true },
      focusedTangent: 'new',
      reveal: 'new',
    });
    expect(onSelect).toHaveBeenCalledWith(null);
  });

  it('closes the box on Cancel and keeps the pick', async () => {
    useDiscussionViewStore.setState({ asking: picked });
    const onSelect = vi.fn();
    const { user } = column({ selection: picked, onAction: vi.fn(), onSelect });
    await user.click(screen.getByRole('button', { name: 'Cancel question' }));
    expect(useDiscussionViewStore.getState().asking).toBeNull();
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('is not the question box once other lines are picked, which it would float against but ask nothing about', () => {
    useDiscussionViewStore.setState({ asking: picked });
    column({ selection: { ...picked, startLine: 5 }, onAction: vi.fn() });
    expect(screen.queryByRole('dialog', { name: 'Ask a tangent' })).toBeNull();
  });

  it('asks no question where there is no folder to ask in', () => {
    useDiscussionViewStore.setState({ asking: picked });
    column({ selection: picked, onAction: vi.fn(), root: null });
    expect(screen.queryByRole('dialog', { name: 'Ask a tangent' })).toBeNull();
  });
});

describe('FileColumn in focus', () => {
  it('opens the runs of unchanged lines, whatever the column chose', () => {
    column({ openUnchanged: true });
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'true');
  });

  it('keeps them folded in the strip', () => {
    column();
    expect(screen.getByTestId('diff')).toHaveAttribute('data-whole', 'false');
  });
});

describe('FileColumn’s link to Explorer with a line', () => {
  it('carries the line when there is one', () => {
    const file = fileFixture('src/a.rs');
    expect(explorerLink(ROOT, file, 12)).toBe(`/explorer?root=${encodeURIComponent(ROOT)}&path=src%2Fa.rs&line=12`);
    expect(explorerLink(ROOT, fileFixture('src/gone.rs', { status: 'deleted' }), 12)).toBe(`/explorer?root=${encodeURIComponent(ROOT)}`);
  });
});

describe('FileColumn in Edit mode', () => {
  const PATH = 'src/a.rs';
  // What `loaded()` gives as the round's head, so the file on disk is the round's version unless a test says it moved.
  const ON_DISK = 'one\n2\n';
  const edit = () => screen.getByTestId('diff').getAttribute('data-editable');

  beforeEach(() => {
    fileOnDisk(ROOT, PATH, ON_DISK);
  });

  it('gives the diff nothing to type in while the page is only reviewing', () => {
    column();
    expect(edit()).toBe('no');
    expect(screen.queryByText('Read only')).toBeNull();
  });

  it('gives the diff something to type in once the file is read, when the page is in Edit mode', () => {
    useEditViewStore.getState().begin();
    column();
    expect(edit()).toBe('yes');
    expect(screen.queryByText('Read only')).toBeNull();
    expect(screen.queryByRole('status')).toBeNull();
  });

  it('is read-only over a comparison with an earlier round, and says why', () => {
    useEditViewStore.getState().begin();
    state.interdiff = { data: undefined, isPending: true, isError: false, error: null, refetch: state.refetch };
    column({ latestRound: 3, choices: { extended: false, wholeFile: false, pointer: false, since: 1 } });
    expect(screen.getByText('Read only')).toHaveAttribute('title', expect.stringContaining('go back to this round to edit it'));
  });

  it.each([
    ['a binary file', { head: side({ binary: true }) }, 'Binary files are not edited here'],
    ['a file too large to read', { head: side({ tooLarge: true }) }, 'This file is too large to edit'],
    ['a file stored with Git LFS', { head: side({ lfs: true }) }, 'This file is stored with Git LFS; the file on disk is its pointer'],
  ])('is read-only for %s, and says why in its header', (_name, over, reason) => {
    useEditViewStore.getState().begin();
    loaded(over);
    column();
    expect(screen.getByText('Read only')).toHaveAttribute('title', reason);
  });

  it('is read-only for a deleted file', () => {
    useEditViewStore.getState().begin();
    column({ file: fileFixture(PATH, { status: 'deleted' }) });
    expect(screen.getByText('Read only')).toHaveAttribute('title', 'The file is deleted in this review');
    expect(edit()).toBe('no');
  });

  it('is read-only when reading the file for editing is refused, with the reason given', () => {
    useEditViewStore.getState().begin();
    fileRefused(ROOT, PATH, 'Lattice only edits files in folders you have opened in Explorer');
    column();
    expect(edit()).toBe('no');
    expect(screen.getByText('Read only')).toHaveAttribute('title', 'Lattice only edits files in folders you have opened in Explorer');
  });

  it('is read-only without a folder to save to', () => {
    useEditViewStore.getState().begin();
    column({ root: null });
    expect(edit()).toBe('no');
  });

  it('has a dot and a Save button in its header while it holds text that is not saved', async () => {
    useEditViewStore.getState().begin();
    const { user } = column();
    expect(screen.queryByRole('img', { name: 'Unsaved changes' })).toBeNull();
    expect(screen.queryByRole('button', { name: `Save ${PATH}` })).toBeNull();
    act(() => typedInto(ROOT, PATH, 'one\nthree\n'));
    expect(screen.getByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: `Save ${PATH}` }));
    await waitFor(() => expect(fileEdit.saves).toEqual([{ root: ROOT, path: PATH, text: 'one\nthree\n' }]));
    await waitFor(() => expect(useEditViewStore.getState().saved).toEqual([PATH]));
    await waitFor(() => expect(screen.queryByRole('img', { name: 'Unsaved changes' })).toBeNull());
  });

  it('keeps its dot on the tab of a folded column, and does not read the file for editing there', () => {
    useEditViewStore.getState().begin();
    act(() => typedInto(ROOT, PATH, 'one\nthree\n'));
    column({ collapsed: true });
    expect(screen.getByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument();
    expect(screen.queryByTestId('diff')).toBeNull();
  });

  it('says so when the file on disk is not the round’s version, which the saved file is not either', () => {
    useEditViewStore.getState().begin();
    fileOnDisk(ROOT, PATH, 'changed on disk\n');
    column();
    expect(screen.getByRole('status')).toHaveTextContent('This file changed on disk after the round was read');
    expect(useEditViewStore.getState().moved).toEqual([PATH]);
  });

  it('does not say so for a file it saved itself', () => {
    useEditViewStore.getState().begin();
    useEditViewStore.getState().noteSaved(PATH);
    fileOnDisk(ROOT, PATH, 'saved by this column\n');
    column();
    expect(screen.queryByRole('status')).toBeNull();
    expect(useEditViewStore.getState().moved).toEqual([]);
  });
});

describe('FileColumn’s Apply on a suggestion', () => {
  const suggestion = (over: Partial<Wire.DiscussionDto> = {}) =>
    discussionFixture({ id: 'd1', comments: [commentFixture({ suggestion: 'let a = 2;' })], ...over });

  beforeEach(() => {
    state.renderBlocks = true;
  });

  it('is on a suggestion in a review of the files on disk', () => {
    column({ discussions: [suggestion()] });
    expect(screen.getByRole('button', { name: 'Apply' })).toBeInTheDocument();
  });

  it('is off in a review of commits, which are history, and without a folder', () => {
    const { unmount } = column({
      discussions: [suggestion()],
      round: { headKind: 'commit', headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) },
    });
    expect(screen.queryByRole('button', { name: 'Apply' })).toBeNull();
    unmount();
    column({ discussions: [suggestion()], root: null });
    expect(screen.queryByRole('button', { name: 'Apply' })).toBeNull();
  });

  it('is off while the page is in Edit mode, where the file on disk is not what the editor holds', () => {
    useEditViewStore.getState().begin();
    column({ discussions: [suggestion()] });
    expect(screen.queryByRole('button', { name: 'Apply' })).toBeNull();
  });
});
