import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { useCodeTangentSummaries } from '@/features/code-tangents';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { codeTangentState, resetCodeTangents, tangentFixture } from '../../__tests__/codeTangentsMock';
import { anchorFixture, commentFixture, discussionFixture } from '../../__tests__/discussionFixtures';
import { fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { fileFixture, ok, ROOT } from '../../__tests__/fixtures';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { FileRail, type FileRailProps } from '../FileRail';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));
vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

type Api = Parameters<typeof renderWithApi>[1];

/** The rail, with the discussions the review has (none, unless a test says). */
function render(ui: ReturnType<typeof railOf>, api: Api = {}) {
  return renderWithApi(<TooltipProvider delayDuration={0}>{ui}</TooltipProvider>, { gitReviewDiscussions: vi.fn().mockResolvedValue(ok([])), ...api });
}
const railOf = (props: Omit<FileRailProps, 'reviewId'>) => <FileRail reviewId="r1" {...props} />;

const initialDiscussions = useDiscussionViewStore.getInitialState();

beforeEach(() => {
  useDiscussionViewStore.setState(initialDiscussions, true);
  resetCodeTangents();
  resetFileEdit();
});

const FILES = [
  fileFixture('src/main.rs', { status: 'modified', viewed: 'yes' }),
  fileFixture('src/new.rs', { status: 'added' }),
  fileFixture('docs/guide.md', { status: 'renamed', oldPath: 'docs/old.md', viewed: 'changedSince' }),
  fileFixture('README.md', { status: 'deleted' }),
];

afterEach(() => useReviewViewStore.setState(useReviewViewStore.getInitialState(), true));

describe('the file list', () => {
  it('lists each file with its status, its name and the folder it is in', () => {
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }));
    const rail = screen.getByRole('navigation', { name: 'Files in this review' });
    expect(within(rail).getAllByRole('button').map((button) => button.getAttribute('title'))).toEqual([
      'src/main.rs',
      'src/new.rs',
      'docs/guide.md',
      'README.md',
    ]);
    const main = within(rail).getByRole('button', { name: /src\/main\.rs/ });
    expect(main).toHaveTextContent('main.rs');
    expect(main).toHaveTextContent('src');
    // The letter says what the tint can't.
    expect(within(main).getByRole('img', { name: 'Modified' })).toHaveTextContent('M');
    expect(within(within(rail).getByRole('button', { name: /src\/new\.rs/ })).getByRole('img', { name: 'Added' })).toHaveTextContent('A');
    expect(within(within(rail).getByRole('button', { name: /docs\/guide\.md/ })).getByRole('img', { name: 'Renamed' })).toHaveTextContent('R');
    expect(within(within(rail).getByRole('button', { name: /README\.md/ })).getByRole('img', { name: 'Deleted' })).toHaveTextContent('D');
  });

  it('says in words which files are viewed, and which changed since', () => {
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }));
    expect(screen.getByRole('button', { name: 'src/main.rs, modified, viewed' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'docs/guide.md, renamed, changed since viewed' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'src/new.rs, added' })).toBeInTheDocument();
  });

  it('lists the files in the order the strip shows its columns', () => {
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }));
    const order = () => screen.getAllByRole('button').map((button) => button.getAttribute('title'));
    expect(order()).toEqual(['src/main.rs', 'src/new.rs', 'docs/guide.md', 'README.md']);
    act(() => useReviewViewStore.getState().setColumnOrder('unviewed'));
    expect(order()).toEqual(['src/new.rs', 'docs/guide.md', 'README.md', 'src/main.rs']);
  });

  it('marks a file that has text typed in and not saved, in words as well as with a dot', () => {
    fileOnDisk(ROOT, 'src/new.rs', 'one\n');
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn(), root: ROOT }));
    expect(screen.getByRole('button', { name: 'src/new.rs, added' }).querySelector('[title="Unsaved changes"]')).toBeNull();
    act(() => typedInto(ROOT, 'src/new.rs', 'two\n'));
    const unsaved = screen.getByRole('button', { name: 'src/new.rs, added, unsaved edits' });
    expect(unsaved.querySelector('[title="Unsaved changes"]')).not.toBeNull();
    expect(screen.getByRole('button', { name: 'src/main.rs, modified, viewed' })).toBeInTheDocument();
  });

  it('shows a file at the top level by its name alone', () => {
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }));
    expect(screen.getByRole('button', { name: /README\.md/ })).toHaveTextContent(/^D?README\.md$/);
  });

  it('marks the focused file, and only it', () => {
    render(railOf({ files: FILES, focusedPath: 'src/new.rs', onSelect: vi.fn() }));
    expect(screen.getByRole('button', { name: /src\/new\.rs/ })).toHaveAttribute('aria-current', 'true');
    expect(screen.getAllByRole('button').filter((button) => button.hasAttribute('aria-current'))).toHaveLength(1);
  });

  it('reports the file that was pressed', async () => {
    const onSelect = vi.fn();
    render(railOf({ files: FILES, focusedPath: null, onSelect }));
    await userEvent.setup().click(screen.getByRole('button', { name: /docs\/guide\.md/ }));
    expect(onSelect).toHaveBeenCalledWith('docs/guide.md');
  });

  it('keeps the focused file in view as the focus moves', () => {
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    const { rerender } = render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }));
    scrollIntoView.mockClear();
    rerender(<TooltipProvider>{railOf({ files: FILES, focusedPath: 'README.md', onSelect: vi.fn() })}</TooltipProvider>);
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' });
  });
});

describe('discussions in the file list', () => {
  const files = [fileFixture('src/a.rs', { openDiscussions: 2 }), fileFixture('src/b.rs'), fileFixture('src/c.rs', { openDiscussions: 1 })];

  it('shows how many are open on a file, and says so in its name', () => {
    render(railOf({ files, focusedPath: null, onSelect: vi.fn() }));
    const a = screen.getByRole('button', { name: 'src/a.rs, modified, 2 open discussions' });
    expect(a).toHaveTextContent('2');
    expect(within(a).getByTitle('2 open discussions')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'src/c.rs, modified, 1 open discussion' })).toHaveTextContent('1');
  });

  it('shows no count for a file with none open', () => {
    render(railOf({ files, focusedPath: null, onSelect: vi.fn() }));
    expect(screen.getByRole('button', { name: 'src/b.rs, modified' })).not.toHaveTextContent(/\d/);
  });

  it('puts the count with the file’s other marks', () => {
    render(railOf({ files: [fileFixture('src/a.rs', { openDiscussions: 3, viewed: 'yes' })], focusedPath: null, onSelect: vi.fn() }));
    expect(screen.getByRole('button', { name: 'src/a.rs, modified, viewed, 3 open discussions' })).toBeInTheDocument();
  });
});

describe('Not in this round', () => {
  const gone = (id: string, path: string, over: Parameters<typeof discussionFixture>[0] = {}) =>
    discussionFixture({ id, anchorStatus: 'file_gone', anchor: anchorFixture({ path, startLine: 3, lineCount: 1 }), ...over });
  const listed = (discussions: unknown[], files = FILES) =>
    render(railOf({ files, focusedPath: null, onSelect: vi.fn() }), { gitReviewDiscussions: vi.fn().mockResolvedValue(ok(discussions)) });
  const section = () => screen.findByRole('region', { name: 'Not in this round' });

  it('lists the discussions on files the round no longer has, under the path the file had', async () => {
    listed([
      gone('late', 'src/zebra.rs', { comments: [commentFixture({ id: 'c1', body: 'Why was this moved?\nIt was fine here.' }), commentFixture({ id: 'c2' })] }),
      gone('early', 'docs/old/guide.md', { comments: [commentFixture({ body: 'Keep the table.' })] }),
      discussionFixture({ id: 'here', anchor: anchorFixture({ path: 'src/main.rs' }) }),
      discussionFixture({ id: 'moved-lines', anchorStatus: 'outdated', anchor: anchorFixture({ path: 'src/new.rs' }) }),
    ]);
    const list = within(await section());
    expect(list.getByRole('heading', { name: /Not in this round/ })).toHaveTextContent('2');
    const rows = list.getAllByRole('button');
    // By path, not by when they were written.
    expect(rows.map((row) => row.getAttribute('aria-label'))).toEqual([
      'docs/old/guide.md, 1 comment, not in this round',
      'src/zebra.rs, 2 comments, not in this round',
    ]);
    expect(rows[1]).toHaveAttribute('title', 'src/zebra.rs');
    // The file's name, its folder, the opening words of the first comment, and how many comments there are.
    expect(rows[1]).toHaveTextContent('zebra.rs');
    expect(rows[1]).toHaveTextContent('src');
    expect(rows[1]).toHaveTextContent('Why was this moved?');
    expect(rows[1]).not.toHaveTextContent('It was fine here.');
    expect(rows[1]).toHaveTextContent('2');
  });

  it('is below the files, which are as they were', async () => {
    listed([gone('d1', 'src/gone.rs')]);
    await section();
    const nav = screen.getByRole('navigation', { name: 'Files in this review' });
    expect(within(nav).getByRole('button', { name: 'src/main.rs, modified, viewed' })).toBeInTheDocument();
    expect(within(nav).getByRole('button', { name: 'src/gone.rs, 1 comment, not in this round' })).toBeInTheDocument();
  });

  it('is there when the round has no files left, and the rail is only that', async () => {
    listed([gone('d1', 'src/gone.rs')], []);
    const list = within(await section());
    expect(list.getByRole('button', { name: /src\/gone\.rs/ })).toBeInTheDocument();
    expect(screen.getByRole('navigation', { name: 'Files in this review' })).toBeInTheDocument();
  });

  it('is nothing at all, rail included, with no files and no such discussion', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok([discussionFixture()]));
    const { container } = render(railOf({ files: [], focusedPath: null, onSelect: vi.fn() }), { gitReviewDiscussions });
    await waitFor(() => expect(gitReviewDiscussions).toHaveBeenCalledWith('r1', null));
    expect(container).toBeEmptyDOMElement();
  });

  it('has no heading while no discussion lost its file', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok([discussionFixture()]));
    render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }), { gitReviewDiscussions });
    await waitFor(() => expect(gitReviewDiscussions).toHaveBeenCalled());
    expect(screen.queryByRole('region', { name: 'Not in this round' })).toBeNull();
  });

  it('leaves out the resolved ones while Hide resolved is on', async () => {
    useDiscussionViewStore.setState({ hideResolved: true });
    listed([gone('open', 'src/a.rs'), gone('done', 'src/b.rs', { state: 'resolved' })]);
    const rows = within(await section()).getAllByRole('button');
    expect(rows.map((row) => row.getAttribute('title'))).toEqual(['src/a.rs']);
  });

  describe('a discussion in it', () => {
    const quoted = () =>
      gone('d1', 'src/gone.rs', {
        quoted: ['fn gone() {}'],
        comments: [commentFixture({ id: 'c1', body: 'Why was this moved?' }), commentFixture({ id: 'c2', body: 'Because it is hot.', author: 'assistant' })],
      });

    it('opens whole, with every comment and the lines it was written on, and says the file is not in the round', async () => {
      const user = userEvent.setup();
      listed([quoted()]);
      await user.click(within(await section()).getByRole('button', { name: /src\/gone\.rs/ }));
      const popover = await screen.findByRole('dialog', { name: 'Discussion on src/gone.rs' });
      expect(within(popover).getByText('Why was this moved?')).toBeInTheDocument();
      expect(within(popover).getByText('Because it is hot.')).toBeInTheDocument();
      expect(within(popover).getByText('The file this was written on is not in this round.')).toBeInTheDocument();
      expect(within(popover).getByLabelText('The lines it was written on')).toHaveTextContent('fn gone() {}');
    });

    it('can be resolved, and reopened', async () => {
      const user = userEvent.setup();
      const gitReviewSetDiscussionState = vi.fn().mockResolvedValue(ok(quoted()));
      render(railOf({ files: FILES, focusedPath: null, onSelect: vi.fn() }), {
        gitReviewDiscussions: vi.fn().mockResolvedValue(ok([quoted()])),
        gitReviewSetDiscussionState,
      });
      await user.click(within(await section()).getByRole('button', { name: /src\/gone\.rs/ }));
      await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Resolve' }));
      expect(gitReviewSetDiscussionState).toHaveBeenCalledWith('d1', 'resolved');
    });

    it('can have its comments deleted, after asking', async () => {
      const user = userEvent.setup();
      const gitReviewDeleteComment = vi.fn().mockResolvedValue(ok(null));
      render(railOf({ files: [], focusedPath: null, onSelect: vi.fn() }), {
        gitReviewDiscussions: vi.fn().mockResolvedValue(ok([quoted()])),
        gitReviewDeleteComment,
      });
      await user.click(within(await section()).getByRole('button', { name: /src\/gone\.rs/ }));
      const popover = await screen.findByRole('dialog');
      await user.click(within(popover).getAllByRole('button', { name: 'Delete comment' })[0]!);
      await user.click(within(popover).getByRole('button', { name: 'Delete' }));
      expect(gitReviewDeleteComment).toHaveBeenCalledWith('c1');
    });

    it('closes when it is folded', async () => {
      const user = userEvent.setup();
      listed([quoted()]);
      await user.click(within(await section()).getByRole('button', { name: /src\/gone\.rs/ }));
      await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: /^Fold the discussion/ }));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    });
  });
});

describe('the file list as a filmstrip', () => {
  const round = { headKind: 'worktree' as const, headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) };
  const files = [fileFixture('src/a.rs', { added: 30, removed: 2 }), fileFixture('src/b.rs', { viewed: 'yes' }), fileFixture('src/c.rs')];

  it('draws a thumbnail of the change under each file', () => {
    const { container } = render(railOf({ files, focusedPath: null, onSelect: vi.fn() }));
    expect(container.querySelectorAll('.review-rail-item__minimap')).toHaveLength(3);
    // The size of the change, from the counts the list has: the biggest file's bar is the longest.
    const bar = container.querySelector<HTMLElement>('.review-rail-item__minimap');
    expect(bar?.style.getPropertyValue('--review-minimap')).toContain('linear-gradient');
  });

  it('shows how many tangents a file has, and says so in its name', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { path: 'src/a.rs' }), tangentFixture('t2', { path: 'src/a.rs' })]);
    render(railOf({ files, focusedPath: null, onSelect: vi.fn(), root: ROOT, round }));
    const a = screen.getByRole('button', { name: 'src/a.rs, modified, 2 tangents' });
    expect(a).toHaveTextContent('2');
    expect(within(a).getByTitle('2 tangents')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'src/c.rs, modified' })).toBeInTheDocument();
  });

  it('counts only the tangents that belong in the round', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { path: 'src/a.rs' }), tangentFixture('t2', { path: 'src/a.rs', revision: 'c'.repeat(40) })]);
    render(railOf({ files, focusedPath: null, onSelect: vi.fn(), root: ROOT, round }));
    expect(screen.getByRole('button', { name: 'src/a.rs, modified, 1 tangent' })).toBeInTheDocument();
  });

  it('reads the tangent counts once for the whole list, not once for each file', () => {
    const many = Array.from({ length: 20 }, (_, index) => fileFixture(`src/file${index}.rs`));
    vi.mocked(useCodeTangentSummaries).mockClear();
    render(railOf({ files: many, focusedPath: null, onSelect: vi.fn(), root: ROOT, round }));
    const reads = vi.mocked(useCodeTangentSummaries).mock.calls;
    expect(reads.length).toBeLessThan(many.length);
    expect(reads.every(([root]) => root === ROOT)).toBe(true);
  });

  it('adds up the versions of a file that belong in the round', () => {
    codeTangentState.byPath.set('src/a.rs', [
      tangentFixture('t1', { path: 'src/a.rs' }),
      tangentFixture('t2', { path: 'src/a.rs', revision: round.baseCommit }),
      tangentFixture('t3', { path: 'src/a.rs', revision: round.baseCommit }),
      tangentFixture('t4', { path: 'src/a.rs', revision: 'c'.repeat(40) }),
    ]);
    render(railOf({ files, focusedPath: null, onSelect: vi.fn(), root: ROOT, round }));
    expect(screen.getByRole('button', { name: 'src/a.rs, modified, 3 tangents' })).toBeInTheDocument();
  });

  it('asks for no tangents of a review that has no folder', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { path: 'src/a.rs' })]);
    render(railOf({ files, focusedPath: null, onSelect: vi.fn(), round }));
    expect(screen.getByRole('button', { name: 'src/a.rs, modified' })).toBeInTheDocument();
  });

  describe('scrubbing', () => {
    const at = (path: string): HTMLElement => screen.getByRole('button', { name: new RegExp(path.replace('.', '\\.')) });
    let elementFromPoint: typeof document.elementFromPoint;

    beforeEach(() => {
      elementFromPoint = document.elementFromPoint;
      // jsdom has no layout: the pointer is over the file whose row is at its height.
      document.elementFromPoint = (_x: number, y: number) => at(y < 20 ? 'src/a.rs' : y < 40 ? 'src/b.rs' : 'src/c.rs');
    });
    afterEach(() => {
      document.elementFromPoint = elementFromPoint;
    });

    it('moves through the files as the pointer drags down the list, and the click that ends it chooses nothing', async () => {
      const onScrub = vi.fn();
      const onSelect = vi.fn();
      render(railOf({ files, focusedPath: null, onSelect, onScrub }));
      const user = userEvent.setup();
      await user.pointer([
        { keys: '[MouseLeft>]', target: at('src/a.rs'), coords: { clientX: 5, clientY: 10 } },
        { target: at('src/b.rs'), coords: { clientX: 5, clientY: 30 } },
        { target: at('src/c.rs'), coords: { clientX: 5, clientY: 50 } },
        { keys: '[/MouseLeft]', target: at('src/c.rs'), coords: { clientX: 5, clientY: 50 } },
      ]);
      expect(onScrub.mock.calls).toEqual([['src/b.rs'], ['src/c.rs']]);
      expect(onSelect).not.toHaveBeenCalled();
    });

    it('keeps the pointer for the list once the drag leaves the file it started on, so it goes on outside the list', async () => {
      render(railOf({ files, focusedPath: null, onSelect: vi.fn(), onScrub: vi.fn() }));
      const capture = vi.fn();
      // jsdom has no pointer capture.
      at('src/a.rs').closest('ul')!.setPointerCapture = capture;
      const user = userEvent.setup();
      await user.pointer({ keys: '[MouseLeft>]', target: at('src/a.rs'), coords: { clientX: 5, clientY: 10 } });
      // Not on pointer down: a captured pointer sends the click to the list instead of the row's button.
      expect(capture).not.toHaveBeenCalled();
      await user.pointer({ target: at('src/b.rs'), coords: { clientX: 5, clientY: 30 } });
      await user.pointer({ target: at('src/c.rs'), coords: { clientX: 5, clientY: 50 } });
      expect(capture).toHaveBeenCalledTimes(1);
      await user.pointer({ keys: '[/MouseLeft]', target: at('src/c.rs'), coords: { clientX: 5, clientY: 50 } });
    });

    it('does not scrub without a way to, and a plain click still chooses a file', async () => {
      const onSelect = vi.fn();
      render(railOf({ files, focusedPath: null, onSelect }));
      await userEvent.setup().click(at('src/b.rs'));
      expect(onSelect).toHaveBeenCalledWith('src/b.rs');
    });
  });
});
