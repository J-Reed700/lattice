import { createRef, type ReactNode } from 'react';

import { getChunks, getOriginalDoc, uncollapseUnchanged } from '@codemirror/merge';
import { EditorView } from '@codemirror/view';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { backendLines, blockSpans, chunkSpans, docOf, lineDiff } from '../../model/__tests__/diffFixtures';
import { DiffView, type DiffViewHandle, type DiffViewProps, type InlineBlock } from '../DiffView';

const PATH = 'notes.txt';
const numbered = (count: number, replaced: Record<number, string> = {}, dropped: number[] = []) =>
  Array.from({ length: count }, (_value, index) => index + 1)
    .filter((line) => !dropped.includes(line))
    .map((line) => `${replaced[line] ?? `statement_${String(line).padStart(2, '0')}`}\n`)
    .join('');

// Three changes: line 3 replaced, line 9 deleted, a line added before the last.
const BASE = numbered(12);
const HEAD = numbered(12, { 3: 'changed_03' }, [9]).replace('statement_12\n', 'inserted_a\nstatement_12\n');
// One change at the top of a long file, so a long run of unchanged lines folds away.
const LONG_BASE = numbered(30);
const LONG_HEAD = numbered(30, { 1: 'changed_01' });

function props(over: Partial<DiffViewProps> = {}): DiffViewProps {
  const base = over.base === undefined ? BASE : over.base;
  const head = over.head === undefined ? HEAD : over.head;
  return {
    path: PATH,
    language: null,
    mode: 'unified',
    wrap: false,
    base,
    head,
    diff: lineDiff(base ?? '', head ?? ''),
    counts: { base: backendLines(base ?? '').length, head: backendLines(head ?? '').length },
    wholeFile: false,
    selection: null,
    onSelect: vi.fn(),
    memoryKey: 'k',
    ...over,
  };
}

function mount(over: Partial<DiffViewProps> = {}) {
  const first = props(over);
  const rendered = render(<DiffView {...first} />);
  return {
    props: first,
    ...rendered,
    update: (next: Partial<DiffViewProps>) => rendered.rerender(<DiffView {...first} {...next} />),
  };
}

const editors = () => Array.from(document.querySelectorAll<HTMLElement>('.cm-editor')).map((dom) => EditorView.findFromDOM(dom)!);
const lineClass = (view: EditorView, line: number) => view.dom.querySelectorAll('.cm-line')[line - 1]!.className;

/** Presses a line number in an editor. jsdom has no layout, so the line under the pointer is given. */
function pressNumber(view: EditorView, line: number, init: MouseEventInit = {}) {
  const block = view.lineBlockAt(view.state.doc.line(line).from);
  const spy = vi.spyOn(view, 'lineBlockAtHeight').mockReturnValue(block);
  const numbers = view.dom.querySelectorAll('.cm-lineNumbers .cm-gutterElement');
  fireEvent.mouseDown(numbers[numbers.length - 1]!, { button: 0, ...init });
  fireEvent.mouseUp(window);
  spy.mockRestore();
}

describe('DiffView in a unified view', () => {
  it('shows the head’s text with the backend’s changes marked, the old text between its lines', () => {
    const { props: shown } = mount();
    const [view] = editors();
    expect(editors()).toHaveLength(1);
    expect(view!.state.doc.toString()).toBe(HEAD);
    expect(getOriginalDoc(view!.state).toString()).toBe(BASE);
    const { chunks } = getChunks(view!.state)!;
    expect(chunkSpans(chunks, getOriginalDoc(view!.state), view!.state.doc)).toEqual(blockSpans(shown.diff));
    expect(Array.from(document.querySelectorAll('.cm-deletedLine')).map((row) => row.textContent)).toEqual([
      'statement_03',
      'statement_09',
    ]);
  });

  it('draws texts with no final line break as the backend’s hunks, with the line break for display', () => {
    const { props: shown } = mount({ base: 'a\nb', head: 'a\nb\nc' });
    const [view] = editors();
    expect(view!.state.doc.toString()).toBe('a\nb\nc\n');
    const spans = chunkSpans(getChunks(view!.state)!.chunks, getOriginalDoc(view!.state), view!.state.doc);
    expect(spans).toEqual(blockSpans(shown.diff));
    expect(spans).toEqual([{ old: { start: 3, count: 0 }, new: { start: 3, count: 1 } }]);
  });

  it('is read-only, splits lines at line feeds only, and offers no merge controls', () => {
    mount({ base: 'a\r\nb\n', head: 'a\r\nB\n' });
    const [view] = editors();
    expect(view!.state.readOnly).toBe(true);
    expect(view!.contentDOM.getAttribute('contenteditable')).toBe('false');
    expect(view!.state.doc.line(1).text).toBe('a\r');
    expect(document.querySelector('.cm-chunkButtons')).toBeNull();
  });

  it('marks the changed lines, draws the change gutter and labels the content', () => {
    mount();
    const [view] = editors();
    expect(lineClass(view!, 3)).toContain('cm-changedLine');
    expect(lineClass(view!, 4)).not.toContain('cm-changedLine');
    expect(view!.dom.querySelector('.cm-changeGutter')).not.toBeNull();
    expect(view!.contentDOM).toHaveAttribute('aria-label', `Contents of ${PATH}`);
  });

  it('folds long runs of unchanged lines, and opens them all for the whole file', () => {
    const { unmount } = mount({ base: LONG_BASE, head: LONG_HEAD });
    expect(document.querySelector('.cm-collapsedLines')).toHaveTextContent('27 unchanged lines');
    unmount();
    mount({ base: LONG_BASE, head: LONG_HEAD, wholeFile: true });
    expect(document.querySelector('.cm-collapsedLines')).toBeNull();
  });
});

describe('DiffView with a removed block longer than the package draws in full', () => {
  // The package draws such a block as its first 1,000 lines, a "more lines" button and its last 1,000.
  const base = `${numbered(2500)}kept\n`;
  const rows = () => Array.from(document.querySelectorAll('.cm-deletedLine'));
  const picked = (startLine: number) => ({ path: PATH, side: 'base', startLine, lineCount: 1 });

  it('picks the line a row shows, the rows after the button counting from the end of the block', () => {
    const { props: shown } = mount({ base, head: 'kept\n' });
    expect(rows()).toHaveLength(2000);
    expect(document.querySelector('.cm-deletedChunk .cm-collapsedLines')).not.toBeNull();
    for (const [row, line] of [
      [0, 1],
      [999, 1000],
      [1000, 1501],
      [1999, 2500],
    ] as const) {
      fireEvent.click(rows()[row]!);
      expect(shown.onSelect).toHaveBeenLastCalledWith(picked(line));
    }
  });

  it('numbers the rows straight through once the button has opened the middle', () => {
    const { props: shown } = mount({ base, head: 'kept\n' });
    fireEvent.click(document.querySelector('.cm-deletedChunk .cm-collapsedLines')!);
    expect(rows()).toHaveLength(2500);
    fireEvent.click(rows()[1200]!);
    expect(shown.onSelect).toHaveBeenLastCalledWith(picked(1201));
  });

  it('paints the row of a picked line after the button, and no other', async () => {
    mount({ base, head: 'kept\n', selection: { path: PATH, side: 'base', startLine: 2500, lineCount: 1 } });
    await waitFor(() => expect(rows()[1999]!.classList.contains('cm-review-selected')).toBe(true));
    expect(rows().filter((row) => row.classList.contains('cm-review-selected'))).toHaveLength(1);
  });
});

describe('DiffView in a split view', () => {
  it('shows the old text beside the new, with the same chunks on both', () => {
    const { props: shown } = mount({ mode: 'split' });
    const [a, b] = editors();
    expect(editors()).toHaveLength(2);
    expect(a!.state.doc.toString()).toBe(BASE);
    expect(b!.state.doc.toString()).toBe(HEAD);
    expect(getChunks(a!.state)!.side).toBe('a');
    expect(getChunks(b!.state)!.side).toBe('b');
    const spans = chunkSpans(getChunks(b!.state)!.chunks, a!.state.doc, b!.state.doc);
    expect(spans).toEqual(blockSpans(shown.diff));
    expect(a!.contentDOM).toHaveAttribute('aria-label', `Old version of ${PATH}`);
    expect(b!.contentDOM).toHaveAttribute('aria-label', `New version of ${PATH}`);
    expect(document.querySelector('.cm-merge-revert')).toBeNull();
  });

  it('keeps the two panes level when one is scrolled down', () => {
    mount({ mode: 'split' });
    const [a, b] = editors();
    a!.scrollDOM.scrollTop = 120;
    fireEvent.scroll(a!.scrollDOM);
    expect(b!.scrollDOM.scrollTop).toBe(120);
    b!.scrollDOM.scrollTop = 40;
    fireEvent.scroll(b!.scrollDOM);
    expect(a!.scrollDOM.scrollTop).toBe(40);
  });
});

describe('DiffView with one version', () => {
  it('shows an added file’s lines as all added', () => {
    mount({ base: null, head: 'one\ntwo\n' });
    const [view] = editors();
    expect(editors()).toHaveLength(1);
    expect(view!.dom).toHaveClass('cm-review-whole-added');
    expect(view!.state.doc.toString()).toBe('one\ntwo\n');
    expect(getChunks(view!.state)).toBeNull();
  });

  it('shows a deleted file’s lines as all removed, and picks them on the base side', () => {
    const { props: shown } = mount({ base: 'one\ntwo\n', head: null });
    const [view] = editors();
    expect(view!.dom).toHaveClass('cm-review-whole-removed');
    pressNumber(view!, 2);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'base', startLine: 2, lineCount: 1 });
  });

  it('has no change to move to', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ base: null, head: 'one\n', ref });
    expect(ref.current!.goToChange(1)).toBe(false);
  });
});

describe('DiffView keeps its editors', () => {
  it('through a change of wrap, which goes in through a compartment', () => {
    const { update } = mount();
    const before = editors()[0]!;
    expect(before.contentDOM).not.toHaveClass('cm-lineWrapping');
    update({ wrap: true });
    expect(editors()[0]).toBe(before);
    expect(before.contentDOM).toHaveClass('cm-lineWrapping');
    update({ wrap: false });
    expect(before.contentDOM).not.toHaveClass('cm-lineWrapping');
  });

  it('through a change of the selection, and builds them again for another mode', () => {
    const { update } = mount();
    const before = editors()[0]!;
    update({ selection: { path: PATH, side: 'head', startLine: 4, lineCount: 2 } });
    expect(editors()[0]).toBe(before);
    expect(lineClass(before, 4)).toContain('cm-review-selected');
    expect(lineClass(before, 5)).toContain('cm-review-selected');
    expect(lineClass(before, 6)).not.toContain('cm-review-selected');

    update({ mode: 'split' });
    expect(editors()).toHaveLength(2);
    expect(before.dom.isConnected).toBe(false);
  });
});

describe('DiffView paints the pick it is given', () => {
  it('on the side it belongs to, in a split view', () => {
    mount({ mode: 'split', selection: { path: PATH, side: 'base', startLine: 5, lineCount: 1 } });
    const [a, b] = editors();
    expect(lineClass(a!, 5)).toContain('cm-review-selected');
    expect(lineClass(b!, 5)).not.toContain('cm-review-selected');
  });

  it('on the removed lines of a unified view, for a pick on the base side', async () => {
    const { update } = mount({ selection: { path: PATH, side: 'base', startLine: 9, lineCount: 1 } });
    const rows = () => Array.from(document.querySelectorAll('.cm-deletedLine'));
    await waitFor(() => expect(rows().map((row) => row.classList.contains('cm-review-selected'))).toEqual([false, true]));
    update({ selection: null });
    await waitFor(() => expect(rows().some((row) => row.classList.contains('cm-review-selected'))).toBe(false));
  });

  it('on no editor for a pick in another file', () => {
    mount({ selection: { path: 'other.txt', side: 'head', startLine: 4, lineCount: 1 } });
    expect(lineClass(editors()[0]!, 4)).not.toContain('cm-review-selected');
  });
});

describe('DiffView reports what the reader picks', () => {
  it('a head line by its number in a unified view, then a run by shift-click, then clears it', () => {
    const { props: shown, update } = mount();
    const view = editors()[0]!;
    pressNumber(view, 3);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 3, lineCount: 1 });

    update({ selection: { path: PATH, side: 'head', startLine: 3, lineCount: 1 } });
    pressNumber(view, 6, { shiftKey: true });
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 3, lineCount: 4 });

    pressNumber(view, 3);
    expect(shown.onSelect).toHaveBeenLastCalledWith(null);
  });

  it('the pane’s own side in a split view', () => {
    const { props: shown } = mount({ mode: 'split' });
    const [a, b] = editors();
    pressNumber(a!, 4);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'base', startLine: 4, lineCount: 1 });
    pressNumber(b!, 2);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 2, lineCount: 1 });
  });

  it('nothing for the empty line after a final line break', () => {
    const { props: shown } = mount();
    const view = editors()[0]!;
    pressNumber(view, view.state.doc.lines);
    expect(shown.onSelect).toHaveBeenLastCalledWith(null);
  });

  it('a removed line of a unified view, by clicking it, on the base side', () => {
    const { props: shown } = mount();
    const [first, second] = Array.from(document.querySelectorAll('.cm-deletedLine'));
    fireEvent.click(first!);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'base', startLine: 3, lineCount: 1 });
    fireEvent.click(second!);
    expect(shown.onSelect).toHaveBeenLastCalledWith({ path: PATH, side: 'base', startLine: 9, lineCount: 1 });
  });
});

describe('DiffView’s handle', () => {
  it('moves to the next and previous change, and round again past the last', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ ref });
    const view = editors()[0]!;
    const { chunks } = getChunks(view.state)!;
    const at = () => view.state.selection.main.head;

    expect(ref.current!.goToChange(1)).toBe(true);
    expect(at()).toBe(chunks[0]!.fromB);
    ref.current!.goToChange(1);
    expect(at()).toBe(chunks[1]!.fromB);
    ref.current!.goToChange(1);
    ref.current!.goToChange(1);
    expect(at()).toBe(chunks[0]!.fromB);
    ref.current!.goToChange(-1);
    expect(at()).toBe(chunks[2]!.fromB);
  });

  it('scrolls a page, less a few lines, either way', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ ref });
    const scroller = editors()[0]!.scrollDOM;
    Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 400 });
    ref.current!.scrollPage(1);
    expect(scroller.scrollTop).toBe(352);
    ref.current!.scrollPage(-1);
    expect(scroller.scrollTop).toBe(0);
  });

  it('opens the find bar', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ ref });
    expect(screen.queryByRole('search')).toBeNull();
    ref.current!.openSearch();
    expect(screen.getByRole('search')).toBeInTheDocument();
  });
});

describe('DiffView’s memory', () => {
  const opened = (view: EditorView) => view.state.doc.line(5).from;

  it('reports how far the column was scrolled and which folded runs the reader opened when it goes', () => {
    const onMemory = vi.fn();
    const { unmount } = mount({ base: LONG_BASE, head: LONG_HEAD, onMemory });
    const view = editors()[0]!;
    view.dispatch({ effects: uncollapseUnchanged.of(opened(view)) });
    expect(document.querySelector('.cm-collapsedLines')).toBeNull();
    view.scrollDOM.scrollTop = 80;
    fireEvent.scroll(view.scrollDOM);
    const position = opened(view);
    unmount();
    expect(onMemory).toHaveBeenCalledWith({ key: 'k', scrollTop: 80, expanded: [[position]] });
  });

  it('puts both back when the column comes back for the same diff', () => {
    const memory = { key: 'k', scrollTop: 120, expanded: [[docOf(LONG_HEAD).line(5).from]] };
    mount({ base: LONG_BASE, head: LONG_HEAD, memory });
    const view = editors()[0]!;
    expect(document.querySelector('.cm-collapsedLines')).toBeNull();
    expect(view.scrollDOM.scrollTop).toBe(120);
  });

  it('keeps the place it was put back at when it goes before the scroll that puts it back is seen', () => {
    const onMemory = vi.fn();
    const memory = { key: 'k', scrollTop: 120, expanded: [] };
    const { unmount } = mount({ base: LONG_BASE, head: LONG_HEAD, memory, onMemory });
    unmount();
    expect(onMemory).toHaveBeenCalledWith({ key: 'k', scrollTop: 120, expanded: [[]] });
  });

  it('forgets them for another diff', () => {
    mount({ base: LONG_BASE, head: LONG_HEAD, memory: { key: 'other', scrollTop: 120, expanded: [[docOf(LONG_HEAD).line(5).from]] } });
    expect(document.querySelector('.cm-collapsedLines')).not.toBeNull();
    expect(editors()[0]!.scrollDOM.scrollTop).toBe(0);
  });

  it('keeps the runs opened in each pane of a split view', () => {
    const onMemory = vi.fn();
    const { unmount } = mount({ mode: 'split', base: LONG_BASE, head: LONG_HEAD, onMemory });
    const [a, b] = editors();
    a!.dispatch({ effects: uncollapseUnchanged.of(opened(a!)) });
    b!.dispatch({ effects: uncollapseUnchanged.of(opened(b!)) });
    const positions = [opened(a!), opened(b!)];
    unmount();
    expect(onMemory).toHaveBeenCalledWith({ key: 'k', scrollTop: 0, expanded: [[positions[0]], [positions[1]]] });
  });
});

// Blocks between the lines (design §12.4) -----------------------------------------

const NOTE = { tone: 'open' as const, label: 'Discussion, 1 comment, open. Press to fold it.', count: 1, folded: false };
const block = (key: string, side: 'base' | 'head', startLine: number, endLine = startLine, content?: ReactNode): InlineBlock => ({
  key,
  side,
  startLine,
  endLine,
  note: NOTE,
  content: content ?? <p>{`content of ${key}`}</p>,
});
const blockEl = (key: string) => document.querySelector<HTMLElement>(`[data-review-block="${key}"]`);
const notes = () => Array.from(document.querySelectorAll<HTMLElement>('.cm-review-note'));

/** Presses the gutter beside a line of an editor; jsdom has no layout, so the line under the pointer is given. */
function pressGutter(view: EditorView, line: number) {
  const spy = vi.spyOn(view, 'lineBlockAtHeight').mockReturnValue(view.lineBlockAt(view.state.doc.line(line).from));
  const elements = view.dom.querySelectorAll('.cm-review-notes .cm-gutterElement');
  fireEvent.click(elements[elements.length - 1]!);
  spy.mockRestore();
}

describe('DiffView’s blocks in a unified view', () => {
  it('draw a discussion’s content under its last line, and mark its lines in the gutter', () => {
    mount({ blocks: [block('d1', 'head', 4, 5)] });
    const element = blockEl('d1');
    expect(element).toHaveClass('cm-review-block');
    expect(element?.previousElementSibling).toHaveTextContent('statement_05');
    expect(element?.nextElementSibling).toHaveTextContent('statement_06');
    expect(element).toContainElement(screen.getByText('content of d1'));
    expect(notes()).toHaveLength(2);
    expect(notes()[0]).toHaveClass('cm-review-note--first');
    expect(notes()[0]).toHaveTextContent('1');
  });

  it('put a discussion on removed lines under the removed lines, above the line that follows them', () => {
    mount({ blocks: [block('d2', 'base', 3)] });
    const element = blockEl('d2');
    expect(element?.previousElementSibling).toHaveClass('cm-deletedChunk');
    expect(element?.nextElementSibling).toHaveTextContent('changed_03');
    expect(screen.getByText('content of d2')).toBeInTheDocument();
    // Removed lines have no gutter to mark.
    expect(notes()).toHaveLength(0);
  });

  it('put a discussion on unchanged base lines where they are in the head', () => {
    mount({ blocks: [block('d3', 'base', 5)] });
    expect(blockEl('d3')?.previousElementSibling).toHaveTextContent('statement_05');
  });

  it('follow the blocks they are given, without building the editors again', () => {
    const { update } = mount({ blocks: [block('d1', 'head', 4)] });
    const before = editors()[0]!;
    expect(screen.getByText('content of d1')).toBeInTheDocument();
    update({ blocks: [block('d1', 'head', 4, 4, <p>new content</p>), block('d4', 'head', 7)] });
    expect(editors()[0]).toBe(before);
    expect(screen.getByText('new content')).toBeInTheDocument();
    expect(blockEl('d4')?.previousElementSibling).toHaveTextContent('statement_07');
    update({ blocks: [] });
    expect(blockEl('d1')).toBeNull();
    expect(screen.queryByText('new content')).toBeNull();
    expect(notes()).toHaveLength(0);
  });

  it('open the folded run that holds a discussion’s line', () => {
    mount({ base: LONG_BASE, head: LONG_HEAD, blocks: [block('far', 'head', 20)] });
    expect(document.querySelector('.cm-collapsedLines')).toBeNull();
    expect(blockEl('far')?.previousElementSibling).toHaveTextContent('statement_20');
  });

  it('leave a run folded when the discussion is on a line beside the change, which is never folded', () => {
    mount({ base: LONG_BASE, head: LONG_HEAD, blocks: [block('near', 'head', 3)] });
    expect(document.querySelector('.cm-collapsedLines')).toHaveTextContent('27 unchanged lines');
    expect(blockEl('near')?.previousElementSibling).toHaveTextContent('statement_03');
  });
});

describe('DiffView’s blocks in a split view', () => {
  it('put each in the pane of its side', () => {
    mount({ mode: 'split', blocks: [block('h', 'head', 5), block('b', 'base', 9)] });
    const [a, b] = editors();
    expect(b!.dom.contains(blockEl('h'))).toBe(true);
    expect(a!.dom.contains(blockEl('b'))).toBe(true);
    expect(blockEl('b')?.previousElementSibling).toHaveTextContent('statement_09');
  });

  it('put a stand-in in the other pane under the same unchanged line, so the lines stay level', () => {
    mount({ mode: 'split', blocks: [block('h', 'head', 6)] });
    const [a] = editors();
    const ghosts = document.querySelectorAll('.cm-review-ghost');
    expect(ghosts).toHaveLength(1);
    expect(a!.dom.contains(ghosts[0]!)).toBe(true);
    expect(ghosts[0]?.previousElementSibling).toHaveTextContent('statement_06');
  });

  it('need no stand-in under a changed line', () => {
    mount({ mode: 'split', blocks: [block('h', 'head', 3), block('b', 'base', 9)] });
    expect(document.querySelectorAll('.cm-review-ghost')).toHaveLength(0);
  });
});

describe('DiffView’s blocks for one version', () => {
  it('go under the lines of an added file, and none for the version it has not', () => {
    mount({ base: null, head: 'one\ntwo\nthree\n', blocks: [block('h', 'head', 2), block('b', 'base', 1)] });
    expect(blockEl('h')?.previousElementSibling).toHaveTextContent('two');
    expect(blockEl('b')).toBeNull();
  });
});

describe('DiffView’s gutter', () => {
  it('asks to fold or unfold a discussion when its marker is pressed', () => {
    const onToggleBlock = vi.fn();
    mount({ blocks: [block('d1', 'head', 4, 5)], onToggleBlock });
    fireEvent.click(notes()[1]!);
    expect(onToggleBlock).toHaveBeenCalledWith(['d1']);
  });

  it('asks to comment on a line when its "+" is pressed, in the version of its pane', () => {
    const onAdd = vi.fn();
    mount({ mode: 'split', onAdd });
    const [a, b] = editors();
    pressGutter(b!, 3);
    expect(onAdd).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 3, lineCount: 1 });
    pressGutter(a!, 4);
    expect(onAdd).toHaveBeenLastCalledWith({ path: PATH, side: 'base', startLine: 4, lineCount: 1 });
  });

  it('asks to comment on the whole pick when the line is in it', () => {
    const onAdd = vi.fn();
    mount({ onAdd, selection: { path: PATH, side: 'head', startLine: 2, lineCount: 3 } });
    const view = editors()[0]!;
    pressGutter(view, 3);
    expect(onAdd).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 2, lineCount: 3 });
    pressGutter(view, 8);
    expect(onAdd).toHaveBeenLastCalledWith({ path: PATH, side: 'head', startLine: 8, lineCount: 1 });
  });

  it('does not ask for the empty line after a final line break', () => {
    const onAdd = vi.fn();
    mount({ onAdd });
    const view = editors()[0]!;
    pressGutter(view, view.state.doc.lines);
    expect(onAdd).not.toHaveBeenCalled();
  });
});

describe('DiffView’s reveal', () => {
  it('scrolls to the block asked for, and says it did', () => {
    const onRevealed = vi.fn();
    mount({ blocks: [block('d1', 'head', 4)], reveal: 'd1', onRevealed });
    expect(onRevealed).toHaveBeenCalledWith('d1');
  });

  it('waits for a block this diff does not have', () => {
    const onRevealed = vi.fn();
    const { update } = mount({ blocks: [block('d1', 'head', 4)], reveal: 'elsewhere', onRevealed });
    expect(onRevealed).not.toHaveBeenCalled();
    update({ blocks: [block('d1', 'head', 4), block('elsewhere', 'head', 6)] });
    expect(onRevealed).toHaveBeenCalledWith('elsewhere');
  });
});

describe('DiffView’s handle: the current change', () => {
  it('is the change the cursor is in, as the lines to comment on, and a removal as the lines it removed', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ ref });
    // Before any key, the next change from the top.
    expect(ref.current!.currentChange()).toEqual({ path: PATH, side: 'head', startLine: 3, lineCount: 1 });
    ref.current!.goToChange(1);
    ref.current!.goToChange(1);
    expect(ref.current!.currentChange()).toEqual({ path: PATH, side: 'base', startLine: 9, lineCount: 1 });
    ref.current!.goToChange(1);
    expect(ref.current!.currentChange()).toEqual({ path: PATH, side: 'head', startLine: 11, lineCount: 1 });
  });

  it('is none for a diff without changes', () => {
    const ref = createRef<DiffViewHandle>();
    mount({ base: 'same\n', head: 'same\n', ref });
    expect(ref.current!.currentChange()).toBeNull();
  });
});
