import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { codeTangentState, resetCodeTangents, tangentFixture } from '../../__tests__/codeTangentsMock';
import { fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { fileFixture, ok, ROOT } from '../../__tests__/fixtures';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { MapGrid, type MapGridProps } from '../MapGrid';

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const round = { headKind: 'worktree' as const, headCommit: 'h'.repeat(40), baseCommit: 'b'.repeat(40) };
const FILES = [
  fileFixture('docs/guide.md', { added: 4, removed: 0, status: 'added' }),
  fileFixture('src/a.rs', { added: 9, removed: 3, openDiscussions: 2 }),
  fileFixture('src/b.rs', { viewed: 'yes', added: null, removed: null }),
  fileFixture('README.md', { status: 'deleted', added: 0, removed: 12 }),
];

function map(over: Partial<MapGridProps> = {}) {
  const props: MapGridProps = {
    reviewId: 'r1',
    snapshotId: 's1',
    files: FILES,
    focusedPath: null,
    root: ROOT,
    round,
    onOpen: vi.fn(),
    ...over,
  };
  const gitReviewSetViewed = vi.fn().mockResolvedValue(ok(null));
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <MapGrid {...props} />
    </TooltipProvider>,
    { gitReviewSetViewed },
  );
  return { ...view, props, gitReviewSetViewed, user: userEvent.setup() };
}

const tile = (path: string) => screen.getByRole('button', { name: new RegExp(`^${path.replace('.', '\\.')}, .*Zoom in$`) });
const initial = useReviewViewStore.getInitialState();

beforeEach(() => {
  useReviewViewStore.setState(initial, true);
  resetCodeTangents();
  resetFileEdit();
});

describe('the map', () => {
  it('is a labelled region with a tile for each file, named by everything it shows', () => {
    map();
    const region = screen.getByRole('region', { name: 'Map of the changed files' });
    expect(within(region).getAllByRole('button', { name: /Zoom in$/ })).toHaveLength(4);
    expect(tile('src/a.rs')).toHaveAccessibleName('src/a.rs, modified, 2 open discussions. Zoom in');
    expect(tile('src/b.rs')).toHaveAccessibleName('src/b.rs, modified, viewed. Zoom in');
    expect(tile('README.md')).toHaveAccessibleName('README.md, deleted. Zoom in');
  });

  it('names each directory as its files begin, in tree order only', () => {
    const { unmount } = map();
    const headings = () => Array.from(document.querySelectorAll('.review-map__heading')).map((heading) => heading.textContent);
    expect(headings()).toEqual(['docs', 'src', 'Top level']);
    unmount();
    useReviewViewStore.getState().setColumnOrder('largest');
    map();
    expect(headings()).toEqual([]);
  });

  it('shows the lines each file changed, and says when they are not counted yet', () => {
    map();
    expect(tile('src/a.rs')).toHaveTextContent('+9 −3');
    expect(tile('docs/guide.md')).toHaveTextContent('+4 −0');
    expect(tile('src/b.rs')).toHaveTextContent('Not counted yet');
  });

  it('shows the name above the directory, and a thumbnail of the change in each', () => {
    map();
    expect(tile('src/a.rs')).toHaveTextContent('a.rs');
    expect(within(tile('src/a.rs')).getByText('src')).toBeInTheDocument();
    expect(document.querySelectorAll('.review-tile__minimap')).toHaveLength(4);
  });

  it('counts the discussions and the tangents on a file', () => {
    codeTangentState.byPath.set('src/a.rs', [tangentFixture('t1', { path: 'src/a.rs' }), tangentFixture('t2', { path: 'src/a.rs' })]);
    map();
    expect(within(tile('src/a.rs')).getByTitle('2 open discussions')).toBeInTheDocument();
    expect(within(tile('src/a.rs')).getByTitle('2 tangents')).toBeInTheDocument();
    expect(within(tile('src/b.rs')).queryByTitle(/tangent/)).toBeNull();
  });

  it('marks the tile of a file with text typed in and not saved, and says so in its name', () => {
    fileOnDisk(ROOT, 'src/a.rs', 'one\n');
    typedInto(ROOT, 'src/a.rs', 'two\n');
    map();
    expect(tile('src/a.rs')).toHaveAccessibleName('src/a.rs, modified, 2 open discussions, unsaved edits. Zoom in');
    expect(within(tile('src/a.rs')).getByTitle('Unsaved changes')).toBeInTheDocument();
    expect(within(tile('src/b.rs')).queryByTitle('Unsaved changes')).toBeNull();
  });

  it('lights the file the reader is in, and puts only that tile in the tab order', () => {
    map({ focusedPath: 'src/b.rs' });
    expect(tile('src/b.rs')).toHaveAttribute('aria-current', 'true');
    expect(tile('src/b.rs')).toHaveAttribute('tabindex', '0');
    expect(tile('src/a.rs')).toHaveAttribute('tabindex', '-1');
    expect(tile('src/b.rs').closest('li')).toHaveAttribute('data-lit', 'true');
  });

  it('puts the first tile in the tab order when no file is current', () => {
    map();
    expect(tile('docs/guide.md')).toHaveAttribute('tabindex', '0');
  });

  it('marks each tile with its path, for the transition into its column', () => {
    map();
    expect(Array.from(document.querySelectorAll('[data-flip]')).map((tile) => tile.getAttribute('data-flip'))).toEqual([
      'docs/guide.md',
      'src/a.rs',
      'src/b.rs',
      'README.md',
    ]);
  });
});

describe('zooming into a file', () => {
  it('is what pressing its tile does', async () => {
    const { props, user } = map();
    await user.click(tile('src/a.rs'));
    expect(props.onOpen).toHaveBeenCalledWith('src/a.rs');
  });

  it('is what Enter does on the tile that has the focus', async () => {
    const { props, user } = map({ focusedPath: 'src/b.rs' });
    tile('src/b.rs').focus();
    await user.keyboard('{Enter}');
    expect(props.onOpen).toHaveBeenCalledWith('src/b.rs');
  });
});

describe('the keys on the map', () => {
  it('moves the focus from tile to tile with the arrow keys, and makes that tile the current file', async () => {
    const { user } = map({ focusedPath: 'src/a.rs' });
    tile('src/a.rs').focus();
    await user.keyboard('{ArrowRight}');
    expect(tile('src/b.rs')).toHaveFocus();
    expect(useReviewViewStore.getState().focusedPath).toBe('src/b.rs');
    await user.keyboard('{ArrowLeft}{ArrowLeft}');
    expect(tile('docs/guide.md')).toHaveFocus();
    // The first tile is the end: there is nothing before it.
    await user.keyboard('{ArrowLeft}{ArrowUp}');
    expect(tile('docs/guide.md')).toHaveFocus();
  });

  it('steps by a row on the vertical arrows, which is one tile where the grid has no layout', async () => {
    const { user } = map({ focusedPath: 'src/a.rs' });
    tile('src/a.rs').focus();
    await user.keyboard('{ArrowDown}');
    expect(tile('src/b.rs')).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(tile('src/a.rs')).toHaveFocus();
  });

  describe('by where the tiles are', () => {
    // Three columns and a heading above each directory: a row up or down is not a fixed count of tiles away.
    const PLACES: Record<string, [top: number, left: number]> = {
      'docs/guide.md': [40, 0],
      'src/a.rs': [240, 0],
      'src/b.rs': [240, 200],
      'README.md': [440, 0],
    };
    let layout: { mockRestore: () => void } | undefined;

    beforeEach(() => {
      layout = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
        const [top, left] = PLACES[this.getAttribute('data-path') ?? ''] ?? [0, 0];
        return new DOMRect(left, top, 180, 160);
      });
    });
    afterEach(() => {
      layout?.mockRestore();
    });

    it('moves to the row above or below across a directory heading, to the tile nearest across', async () => {
      const { user } = map({ focusedPath: 'src/b.rs' });
      tile('src/b.rs').focus();
      await user.keyboard('{ArrowUp}');
      expect(tile('docs/guide.md')).toHaveFocus();
      await user.keyboard('{ArrowDown}');
      expect(tile('src/a.rs')).toHaveFocus();
      await user.keyboard('{ArrowDown}');
      expect(tile('README.md')).toHaveFocus();
      // Its column is the first, so it is src/a.rs and not the tile before README.md in the list.
      await user.keyboard('{ArrowUp}');
      expect(tile('src/a.rs')).toHaveFocus();
      expect(useReviewViewStore.getState().focusedPath).toBe('src/a.rs');
    });

    it('stays on the tile when there is no row above the first or below the last', async () => {
      const { user } = map({ focusedPath: 'docs/guide.md' });
      tile('docs/guide.md').focus();
      await user.keyboard('{ArrowUp}');
      expect(tile('docs/guide.md')).toHaveFocus();
      tile('README.md').focus();
      await user.keyboard('{ArrowDown}');
      expect(tile('README.md')).toHaveFocus();
    });
  });

  it('marks the tile viewed on v, and clears it on a second press', async () => {
    const { user, gitReviewSetViewed } = map({ focusedPath: 'src/a.rs' });
    tile('src/a.rs').focus();
    await user.keyboard('v');
    await waitFor(() => expect(gitReviewSetViewed).toHaveBeenLastCalledWith('r1', 'src/a.rs', true));
    tile('src/b.rs').focus();
    await user.keyboard('v');
    await waitFor(() => expect(gitReviewSetViewed).toHaveBeenLastCalledWith('r1', 'src/b.rs', false));
  });

  it('leaves a key with a modifier alone', async () => {
    const { user, gitReviewSetViewed } = map({ focusedPath: 'src/a.rs' });
    tile('src/a.rs').focus();
    await user.keyboard('{Meta>}v{/Meta}');
    expect(gitReviewSetViewed).not.toHaveBeenCalled();
  });
});

describe('the viewed mark on a tile', () => {
  it('shows whether the file is viewed, and toggles it', async () => {
    const { user, gitReviewSetViewed } = map();
    const mark = (path: string) => screen.getByRole('button', { name: `Viewed: ${path}` });
    expect(mark('src/b.rs')).toHaveAttribute('aria-pressed', 'true');
    expect(mark('src/a.rs')).toHaveAttribute('aria-pressed', 'false');
    await user.click(mark('src/a.rs'));
    await waitFor(() => expect(gitReviewSetViewed).toHaveBeenLastCalledWith('r1', 'src/a.rs', true));
  });
});

describe('arriving on the map', () => {
  it('puts the focus on the tile of the file the reader was in', () => {
    map({ focusedPath: 'src/b.rs' });
    expect(tile('src/b.rs')).toHaveFocus();
  });

  it('leaves the focus where it is when something else has it', () => {
    const outside = document.createElement('button');
    document.body.append(outside);
    outside.focus();
    map({ focusedPath: 'src/b.rs' });
    expect(outside).toHaveFocus();
    outside.remove();
  });
});
