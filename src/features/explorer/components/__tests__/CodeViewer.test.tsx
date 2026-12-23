import { foldedRanges, foldEffect, language } from '@codemirror/language';
import { EditorView } from '@codemirror/view';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';

import { editingExtension } from '@/features/file-edit';

import { CodeViewer, type CodeViewerProps } from '../CodeViewer';

const SOURCE = [
  '#include <vector>',
  '',
  'int sum(const std::vector<int>& values) {',
  '  int total = 0;',
  '  for (int value : values) total += value;',
  '  return total;',
  '}',
].join('\n');

function showViewer(props: Partial<CodeViewerProps> = {}) {
  const onSelectLines = vi.fn();
  const base: CodeViewerProps = {
    path: 'src/sum.cpp',
    text: SOURCE,
    language: 'cpp',
    selection: null,
    highlight: null,
    highlightNonce: null,
    onSelectLines,
    ...props,
  };
  const rendered = render(<CodeViewer {...base} />);
  const rerender = (next: Partial<CodeViewerProps>) => rendered.rerender(<CodeViewer {...base} {...next} />);
  return { onSelectLines, rerender };
}

const editor = () => document.querySelector<HTMLElement>('.cm-editor')!;
const view = () => EditorView.findFromDOM(editor())!;
const lineClass = (line: number) => document.querySelectorAll('.cm-line')[line - 1]!.className;

/** Presses a line number. jsdom has no layout, so the line under the pointer is given. */
function pressNumber(line: number, init: MouseEventInit = {}) {
  const current = view();
  const block = current.lineBlockAt(current.state.doc.line(line).from);
  const spy = vi.spyOn(current, 'lineBlockAtHeight').mockReturnValue(block);
  const numbers = document.querySelectorAll('.cm-lineNumbers .cm-gutterElement');
  fireEvent.mouseDown(numbers[numbers.length - 1]!, { button: 0, ...init });
  fireEvent.mouseUp(window);
  spy.mockRestore();
}

let rangeGeometry: { getClientRects?: PropertyDescriptor; getBoundingClientRect?: PropertyDescriptor } = {};

beforeAll(() => {
  // jsdom has no layout engine; CodeMirror measures ranges when it scrolls.
  rangeGeometry = {
    getClientRects: Object.getOwnPropertyDescriptor(Range.prototype, 'getClientRects'),
    getBoundingClientRect: Object.getOwnPropertyDescriptor(Range.prototype, 'getBoundingClientRect'),
  };
  Object.defineProperty(Range.prototype, 'getClientRects', { configurable: true, value: () => [] });
  Object.defineProperty(Range.prototype, 'getBoundingClientRect', { configurable: true, value: () => new DOMRect(0, 0, 0, 16) });
});

afterAll(() => {
  if (rangeGeometry.getClientRects) Object.defineProperty(Range.prototype, 'getClientRects', rangeGeometry.getClientRects);
  else Reflect.deleteProperty(Range.prototype, 'getClientRects');
  if (rangeGeometry.getBoundingClientRect) Object.defineProperty(Range.prototype, 'getBoundingClientRect', rangeGeometry.getBoundingClientRect);
  else Reflect.deleteProperty(Range.prototype, 'getBoundingClientRect');
});

describe('CodeViewer', () => {
  it('shows the text at once and colors it in place once the grammar loads', async () => {
    showViewer({ selection: { startLine: 4, endLine: 4 } });
    const mounted = editor();
    expect(document.querySelector('.cm-content')).toHaveTextContent('#include <vector>');

    await waitFor(() => expect(view().state.facet(language)?.name).toBe('cpp'));
    expect(editor()).toBe(mounted);
    expect(lineClass(4)).toContain('cm-explorer-selected');
  });

  it("uses the backend's language when the path does not name one", async () => {
    showViewer({ path: 'scripts/bootstrap', text: 'echo "$HOME"\n', language: 'shell' });
    await waitFor(() => expect(view().state.facet(language)?.name).toBe('shell'));
  });

  it('recolors the open editor when only the language changes, keeping its marks', async () => {
    const { rerender } = showViewer({
      path: 'scripts/bootstrap',
      text: 'echo "$HOME"\nexit 0\n',
      language: null,
      selection: { startLine: 2, endLine: 2 },
      highlight: { startLine: 1, endLine: 1 },
      highlightNonce: 1,
    });
    const mounted = editor();
    expect(view().state.facet(language)).toBeNull();

    rerender({ language: 'shell' });
    await waitFor(() => expect(view().state.facet(language)?.name).toBe('shell'));
    expect(editor()).toBe(mounted);
    expect(lineClass(2)).toContain('cm-explorer-selected');
    expect(lineClass(1)).toContain('cm-explorer-highlight');

    rerender({ language: null });
    expect(editor()).toBe(mounted);
    expect(view().state.facet(language)).toBeNull();
    expect(lineClass(2)).toContain('cm-explorer-selected');
  });

  it('marks picked and referenced lines, the reference winning where they overlap', () => {
    showViewer({ selection: { startLine: 3, endLine: 5 }, highlight: { startLine: 5, endLine: 6 }, highlightNonce: 1 });
    expect(lineClass(3)).toContain('cm-explorer-selected');
    expect(lineClass(4)).toContain('cm-explorer-selected');
    expect(lineClass(5)).toContain('cm-explorer-highlight');
    expect(lineClass(5)).not.toContain('cm-explorer-selected');
    expect(lineClass(6)).toContain('cm-explorer-highlight');
    expect(lineClass(7)).toBe('cm-line');
  });

  it('picks lines in the gutter: click, shift-click to extend, click the lone line to clear', () => {
    const { onSelectLines, rerender } = showViewer();
    pressNumber(3);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 3 });

    rerender({ selection: { startLine: 3, endLine: 3 } });
    pressNumber(6, { shiftKey: true });
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 6 });

    pressNumber(3);
    expect(onSelectLines).toHaveBeenLastCalledWith(null);
  });

  it('opens a fold that hides the lines an answer points at', async () => {
    const { rerender } = showViewer();
    await waitFor(() => expect(view().state.facet(language)?.name).toBe('cpp'));
    const header = view().state.doc.line(3);
    const body = { from: header.to, to: view().state.doc.line(7).from };
    view().dispatch({ effects: foldEffect.of(body) });
    expect(foldedRanges(view().state).size).toBe(1);

    rerender({ highlight: { startLine: 5, endLine: 5 }, highlightNonce: 1 });
    expect(foldedRanges(view().state).size).toBe(0);
    expect(lineClass(5)).toContain('cm-explorer-highlight');
  });

  it('finds in the file with ⌘F from the page, stepping through matches', async () => {
    const user = userEvent.setup();
    showViewer();
    const composer = document.body.appendChild(document.createElement('textarea'));

    // Typing elsewhere, ⌘F is left to that field.
    fireEvent.keyDown(composer, { key: 'f', metaKey: true });
    expect(screen.queryByRole('search')).toBeNull();

    fireEvent.keyDown(window, { key: 'f', metaKey: true });
    const field = screen.getByRole('textbox', { name: 'Find in file' });
    expect(field).toHaveFocus();

    await user.type(field, 'total');
    expect(screen.getByRole('search')).toHaveTextContent('1 of 3');
    await user.keyboard('{Enter}');
    expect(screen.getByRole('search')).toHaveTextContent('2 of 3');
    await user.keyboard('{Shift>}{Enter}{/Shift}');
    expect(screen.getByRole('search')).toHaveTextContent('1 of 3');

    await user.keyboard('{Backspace}');
    await user.click(screen.getByRole('button', { name: 'Match whole word' }));
    expect(screen.getByRole('button', { name: 'Match whole word' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('search')).toHaveTextContent('No results');

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('search')).toBeNull();
    composer.remove();
  });

  it('marks annotated lines in the gutter, named for what they mark, and reports a press', () => {
    const onPressMark = vi.fn();
    showViewer({ marks: [{ id: 'm1', line: 4, label: 'Tangent: why the loop' }], onPressMark });

    // CodeMirror keeps its gutters from screen readers: the marks are a pointer's way to the cards.
    const mark = document.querySelector<HTMLButtonElement>('button.cm-gutter-mark[data-mark-id="m1"]')!;
    expect(mark).toHaveAccessibleName('Tangent: why the loop');
    fireEvent.click(mark);

    expect(onPressMark).toHaveBeenCalledExactlyOnceWith('m1');
  });

  it('keeps the pick, the marks and the blocks when the language changes', async () => {
    const { rerender } = showViewer({
      selection: { startLine: 4, endLine: 4 },
      marks: [{ id: 'm1', line: 4, label: 'Tangent: why the loop' }],
      inlines: [{ id: 'card', afterLine: 4 }],
      renderInline: () => <p>a card</p>,
    });
    await screen.findByText('a card');

    rerender({ language: 'c' });

    expect(lineClass(4)).toContain('cm-explorer-selected');
    expect(document.querySelector('button.cm-gutter-mark[data-mark-id="m1"]')).not.toBeNull();
    expect(await screen.findByText('a card')).toBeInTheDocument();
  });

  it('fills a block under a line with what the owner renders for it', async () => {
    showViewer({ inlines: [{ id: 'card', afterLine: 4 }], renderInline: (id) => <p>the {id} under the line</p> });

    const content = await screen.findByText('the card under the line');

    const block = content.closest('.cm-inline-block');
    expect(block).not.toBeNull();
    expect(block?.previousElementSibling).toHaveTextContent('int total = 0;');
  });

  it('takes a block away when the owner does, and puts its content away with it', async () => {
    const { rerender } = showViewer({ inlines: [{ id: 'card', afterLine: 4 }], renderInline: () => <p>a card</p> });
    await screen.findByText('a card');

    rerender({ inlines: [] });

    await waitFor(() => expect(screen.queryByText('a card')).not.toBeInTheDocument());
    expect(document.querySelector('.cm-inline-block')).toBeNull();
  });

  it('shows the owner\'s actions under the lines picked, and only while some are picked', () => {
    const { rerender } = showViewer({ selection: { startLine: 3, endLine: 5 }, selectionActions: <button type="button">Ask here</button> });
    expect(screen.getByRole('button', { name: 'Ask here' })).toBeInTheDocument();

    rerender({ selection: null });

    expect(screen.queryByRole('button', { name: 'Ask here' })).not.toBeInTheDocument();
  });

  it('toggles line wrapping in place without rebuilding the editor', () => {
    const { rerender } = showViewer({ selection: { startLine: 4, endLine: 4 } });
    const mounted = editor();
    expect(view().contentDOM).not.toHaveClass('cm-lineWrapping');

    rerender({ selection: { startLine: 4, endLine: 4 }, wrap: true });
    expect(editor()).toBe(mounted);
    expect(view().contentDOM).toHaveClass('cm-lineWrapping');
    expect(lineClass(4)).toContain('cm-explorer-selected');

    rerender({ selection: { startLine: 4, endLine: 4 }, wrap: false });
    expect(editor()).toBe(mounted);
    expect(view().contentDOM).not.toHaveClass('cm-lineWrapping');
  });

  it('picks lines when selecting code text with the pointer', () => {
    const { onSelectLines } = showViewer();
    const current = view();
    current.dispatch({
      selection: { anchor: current.state.doc.line(3).from + 4, head: current.state.doc.line(5).from + 6 },
      userEvent: 'select.pointer',
    });
    expect(onSelectLines).not.toHaveBeenCalled();

    fireEvent.mouseUp(window);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 5 });

    // A drag ending at column 0 of line 6 does not include line 6.
    current.dispatch({
      selection: { anchor: current.state.doc.line(3).from, head: current.state.doc.line(6).from },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(document.body);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 5 });
  });

  it('reports right-click on highlighted text, syncing line selection and suppressing the native menu', () => {
    const onCodeContextMenu = vi.fn();
    const { onSelectLines } = showViewer({ onCodeContextMenu });
    const current = view();
    const from = current.state.doc.line(4).from + 2;
    const to = current.state.doc.line(5).from + 12;
    current.dispatch({ selection: { anchor: from, head: to } });

    const line4 = document.querySelectorAll('.cm-line')[3]!;
    const allowed = fireEvent.contextMenu(line4, { clientX: 180, clientY: 220 });

    expect(allowed).toBe(false);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 4, endLine: 5 });
    expect(onCodeContextMenu).toHaveBeenCalledExactlyOnceWith({
      x: 180,
      y: 220,
      range: { startLine: 4, endLine: 5 },
      selectedText: current.state.sliceDoc(from, to),
    });
  });

  it('uses an existing line pick when right-clicking within it, or picks the clicked line otherwise', () => {
    const onCodeContextMenu = vi.fn();
    const { onSelectLines } = showViewer({
      selection: { startLine: 3, endLine: 5 },
      onCodeContextMenu,
    });

    // Right-click on line 4 (inside picked range 3–5): keeps the whole picked range.
    const line4 = document.querySelectorAll('.cm-line')[3]!;
    fireEvent.contextMenu(line4, { clientX: 90, clientY: 110 });
    expect(onSelectLines).not.toHaveBeenCalled();
    expect(onCodeContextMenu).toHaveBeenLastCalledWith({
      x: 90,
      y: 110,
      range: { startLine: 3, endLine: 5 },
      selectedText: [
        'int sum(const std::vector<int>& values) {',
        '  int total = 0;',
        '  for (int value : values) total += value;',
      ].join('\n'),
    });

    // Right-click on line 1 (outside picked range): selects line 1.
    const line1 = document.querySelectorAll('.cm-line')[0]!;
    fireEvent.contextMenu(line1, { clientX: 50, clientY: 40 });
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 1, endLine: 1 });
    expect(onCodeContextMenu).toHaveBeenLastCalledWith({
      x: 50,
      y: 40,
      range: { startLine: 1, endLine: 1 },
      selectedText: '#include <vector>',
    });
  });

  it('ignores right-clicks inside inline blocks and the search panel', async () => {
    const onCodeContextMenu = vi.fn();
    showViewer({
      inlines: [{ id: 'card', afterLine: 4 }],
      renderInline: () => <p>inline card text</p>,
      onCodeContextMenu,
    });

    const inlineText = await screen.findByText('inline card text');
    expect(fireEvent.contextMenu(inlineText, { clientX: 60, clientY: 80 })).toBe(true);
    expect(onCodeContextMenu).not.toHaveBeenCalled();

    fireEvent.keyDown(window, { key: 'f', metaKey: true });
    const searchInput = screen.getByRole('textbox', { name: 'Find in file' });
    expect(fireEvent.contextMenu(searchInput, { clientX: 60, clientY: 20 })).toBe(true);
    expect(onCodeContextMenu).not.toHaveBeenCalled();
  });

  it('preserves a multi-line gutter pick when WebKit auto-selects a word on right-click', () => {
    const onCodeContextMenu = vi.fn();
    const { onSelectLines } = showViewer({
      selection: { startLine: 3, endLine: 6 },
      onCodeContextMenu,
    });

    // Simulate macOS WebKit auto-selecting a single word on line 4 before firing contextmenu.
    const line4 = document.querySelectorAll('.cm-line')[3]!;
    const walker = document.createTreeWalker(line4, NodeFilter.SHOW_TEXT);
    let wordNode: Text | null = null;
    while (walker.nextNode()) {
      const node = walker.currentNode as Text;
      if (node.data.trim().length > 0) {
        wordNode = node;
        break;
      }
    }
    expect(wordNode).not.toBeNull();
    const domRange = document.createRange();
    domRange.setStart(wordNode!, 0);
    domRange.setEnd(wordNode!, wordNode!.data.length);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(domRange);

    const allowed = fireEvent.contextMenu(line4, { clientX: 90, clientY: 110 });
    sel.removeAllRanges();

    expect(allowed).toBe(false);
    expect(onSelectLines).not.toHaveBeenCalled();
    expect(onCodeContextMenu).toHaveBeenCalledExactlyOnceWith({
      x: 90,
      y: 110,
      range: { startLine: 3, endLine: 6 },
      selectedText: [
        'int sum(const std::vector<int>& values) {',
        '  int total = 0;',
        '  for (int value : values) total += value;',
        '  return total;',
      ].join('\n'),
    });
  });

  it('targets the right-clicked line when right-clicking outside an existing text highlight', () => {
    const onCodeContextMenu = vi.fn();
    const { onSelectLines } = showViewer({ onCodeContextMenu });
    const current = view();
    const from = current.state.doc.line(3).from;
    const to = current.state.doc.line(5).to;
    current.dispatch({ selection: { anchor: from, head: to } });

    const line7 = document.querySelectorAll('.cm-line')[6]!;
    const allowed = fireEvent.contextMenu(line7, { clientX: 40, clientY: 200 });

    expect(allowed).toBe(false);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 7, endLine: 7 });
    expect(onCodeContextMenu).toHaveBeenCalledExactlyOnceWith({
      x: 40,
      y: 200,
      range: { startLine: 7, endLine: 7 },
      selectedText: '}',
    });
  });

  it('leaves the native context menu and disables text picking in Edit mode', () => {
    const onCodeContextMenu = vi.fn();
    const { onSelectLines } = showViewer({
      editing: editingExtension({ onSave: vi.fn(), onChange: vi.fn() }),
      onCodeContextMenu,
    });
    const current = view();

    // Selecting text while editing must not pick lines.
    current.dispatch({
      selection: { anchor: current.state.doc.line(3).from, head: current.state.doc.line(5).to },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(window);
    expect(onSelectLines).not.toHaveBeenCalled();

    // Right-clicking in Edit mode must allow the system menu (Cut / Copy / Paste).
    const line4 = document.querySelectorAll('.cm-line')[3]!;
    expect(fireEvent.contextMenu(line4, { clientX: 80, clientY: 90 })).toBe(true);
    expect(onCodeContextMenu).not.toHaveBeenCalled();
  });

  it('clears a text-highlighted pick when clicking elsewhere, while keeping gutter picks', () => {
    const { onSelectLines, rerender } = showViewer();
    const current = view();

    // Highlight lines 3–5 via pointer drag.
    current.dispatch({
      selection: { anchor: current.state.doc.line(3).from, head: current.state.doc.line(5).to },
      userEvent: 'select.pointer',
    });
    fireEvent.mouseUp(window);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 5 });
    rerender({ selection: { startLine: 3, endLine: 5 } });

    // Click plain code on line 1 (collapsing the selection) -> clears the text-highlight pick.
    const line1 = document.querySelectorAll('.cm-line')[0]!;
    fireEvent.mouseDown(line1, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    current.dispatch({ selection: { anchor: current.state.doc.line(1).from }, userEvent: 'select.pointer' });
    fireEvent.mouseUp(window, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    expect(onSelectLines).toHaveBeenLastCalledWith(null);

    // A deliberate gutter pick stays when clicking inside code.
    onSelectLines.mockClear();
    rerender({ selection: null });
    pressNumber(3);
    expect(onSelectLines).toHaveBeenLastCalledWith({ startLine: 3, endLine: 3 });
    rerender({ selection: { startLine: 3, endLine: 3 } });
    onSelectLines.mockClear();

    fireEvent.mouseDown(line1, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    current.dispatch({ selection: { anchor: current.state.doc.line(1).from }, userEvent: 'select.pointer' });
    fireEvent.mouseUp(window, { button: 0, detail: 1, clientX: 10, clientY: 10 });
    expect(onSelectLines).not.toHaveBeenCalled();
  });
});
