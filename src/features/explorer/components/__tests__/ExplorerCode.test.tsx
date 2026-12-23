import { EditorView } from '@codemirror/view';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import { useExplorerStore } from '@/features/explorer/stores/explorerStore';

import { ExplorerCode } from '../ExplorerCode';

const h = vi.hoisted(() => ({ tangents: [] as unknown[], created: null as unknown }));

vi.mock('@/features/code-tangents', async () => {
  const model = await vi.importActual<typeof import('@/features/code-tangents/model/anchor')>('@/features/code-tangents/model/anchor');
  return {
    anchorProblem: model.anchorProblem,
    endLine: model.endLine,
    linesOf: model.linesOf,
    locateAnchor: model.locateAnchor,
    useCodeTangents: () => ({ tangents: h.tangents, isPending: false }),
    AskTangentPopover: ({ anchor, onAsked, onCancel }: { anchor: { startLine: number; lineCount: number }; onAsked: (tangent: unknown) => void; onCancel: () => void }) => (
      <div role="dialog" aria-label="Ask about lines">
        <p>asking from {anchor.startLine} for {anchor.lineCount}</p>
        <button type="button" onClick={() => onAsked(h.created)}>Send the question</button>
        <button type="button" onClick={onCancel}>Cancel the question</button>
        <textarea aria-label="Question" />
      </div>
    ),
    CodeTangentCard: ({ tangent, onClose, autoFocus }: { tangent: { id: string }; onClose: () => void; autoFocus?: boolean }) => (
      <section aria-label={`Card ${tangent.id}`} data-autofocus={String(Boolean(autoFocus))}>
        <button type="button" onClick={onClose}>Close the card</button>
      </section>
    ),
  };
});

const ROOT = '/work/app';
const PATH = 'src/main.rs';
const TEXT = ['fn main() {', '    run();', '    done();', '}', ''].join('\n');

const tangent = (id: string, startLine: number, lineCount: number, excerpt: string) => ({
  id,
  parentId: 'p1',
  title: `Tangent ${id}`,
  updatedAt: 1,
  replies: 0,
  inherited: 1,
  anchor: { root: ROOT, path: PATH, startLine, lineCount, revision: null, excerpt, surface: 'explorer', reviewId: null },
});

function showCode(props: { onAskInChat?: () => void; text?: string } = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ExplorerCode root={ROOT} path={PATH} text={props.text ?? TEXT} language="rust" onAskInChat={props.onAskInChat} />
    </QueryClientProvider>,
  );
}

const pick = (startLine: number, endLine: number) => act(() => useExplorerStore.getState().setSelection({ startLine, endLine }));
const marks = () => [...document.querySelectorAll<HTMLButtonElement>('button.cm-gutter-mark[data-mark-id]')];

let rangeGeometry: { getClientRects?: PropertyDescriptor; getBoundingClientRect?: PropertyDescriptor } = {};

beforeAll(() => {
  // jsdom has no layout engine; CodeMirror measures ranges when it places a tooltip.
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

beforeEach(() => {
  h.tangents = [];
  h.created = tangent('new', 2, 2, '    run();\n    done();');
  useExplorerStore.setState({ openPath: PATH, selection: null, highlight: null });
});

describe('ExplorerCode: the file\'s tangents', () => {
  it('marks each tangent in the gutter, named for it', () => {
    h.tangents = [tangent('t1', 2, 1, '    run();')];
    showCode();

    expect(marks().map((mark) => mark.getAttribute('aria-label'))).toEqual(['Tangent: Tangent t1']);
    expect(marks()[0]).toHaveAttribute('aria-pressed', 'false');
  });

  it('marks a tangent whose lines the file no longer has as changed, where it was asked', () => {
    h.tangents = [tangent('t1', 2, 1, '    gone();')];
    showCode();

    expect(marks()[0]?.getAttribute('aria-label')).toBe('Tangent: Tangent t1. The file has changed since it was asked.');
    expect(marks()[0]).toHaveAttribute('data-muted', 'true');
  });

  it('follows lines that moved: the mark sits where the same lines are now', () => {
    h.tangents = [tangent('t1', 1, 1, '    run();')];
    showCode();

    // The gutter draws only lines that carry a mark, each pushed down past the lines above it:
    // on line 2, the mark sits one line's height from the top.
    const element = marks()[0]!.closest<HTMLElement>('.cm-gutterElement')!;
    expect(element.style.height).not.toBe('');
    expect(element.style.marginTop).toBe(element.style.height);
  });

  it('opens the card under the last line of the tangent when its mark is pressed, and puts it away when pressed again', () => {
    h.tangents = [tangent('t1', 2, 2, '    run();\n    done();')];
    showCode();

    fireEvent.click(marks()[0]!);

    const block = document.querySelector<HTMLElement>('.cm-inline-block[data-inline-id="t1"]')!;
    expect(within(block).getByRole('region', { name: 'Card t1' })).toBeInTheDocument();
    expect(marks()[0]).toHaveAttribute('aria-pressed', 'true');
    // Under line 3, the last of its two lines: the next sibling is line 4.
    expect(block.previousElementSibling?.textContent).toBe('    done();');

    fireEvent.click(marks()[0]!);
    expect(screen.queryByRole('region', { name: 'Card t1' })).not.toBeInTheDocument();
  });

  it('puts the card away from its own close button', () => {
    h.tangents = [tangent('t1', 2, 1, '    run();')];
    showCode();
    fireEvent.click(marks()[0]!);

    fireEvent.click(screen.getByRole('button', { name: 'Close the card' }));

    expect(screen.queryByRole('region', { name: 'Card t1' })).not.toBeInTheDocument();
    expect(marks()[0]).toHaveAttribute('aria-pressed', 'false');
  });
});

describe('ExplorerCode: asking about the lines picked', () => {
  it('offers a tangent and the chat once lines are picked, and nothing before', () => {
    showCode({ onAskInChat: vi.fn() });
    expect(screen.queryByRole('toolbar')).not.toBeInTheDocument();

    pick(2, 3);

    const bar = screen.getByRole('toolbar', { name: 'Actions for lines 2–3 of main.rs' });
    expect(within(bar).getByRole('button', { name: /Ask a tangent/ })).toBeEnabled();
    expect(within(bar).getByRole('button', { name: 'Ask in the chat' })).toBeInTheDocument();
  });

  it('has no chat button where there is no chat', () => {
    showCode();
    pick(2, 3);

    expect(screen.queryByRole('button', { name: 'Ask in the chat' })).not.toBeInTheDocument();
  });

  it('sends the reader to the chat', async () => {
    const onAskInChat = vi.fn();
    showCode({ onAskInChat });
    pick(2, 3);

    await userEvent.click(screen.getByRole('button', { name: 'Ask in the chat' }));

    expect(onAskInChat).toHaveBeenCalledOnce();
  });

  it('opens the question box on the lines picked, quoting them', async () => {
    showCode();
    pick(2, 3);

    await userEvent.click(screen.getByRole('button', { name: /Ask a tangent/ }));

    expect(screen.getByRole('dialog', { name: 'Ask about lines' })).toBeInTheDocument();
    expect(screen.getByText('asking from 2 for 2')).toBeInTheDocument();
  });

  it('opens the question box with the T key, but not while typing', async () => {
    showCode();
    pick(2, 3);

    fireEvent.keyDown(document.body, { key: 't' });
    expect(screen.getByRole('dialog', { name: 'Ask about lines' })).toBeInTheDocument();

    // A T typed in the question itself is a letter.
    const dialogsBefore = screen.getAllByRole('dialog').length;
    fireEvent.keyDown(screen.getByLabelText('Question'), { key: 't' });
    expect(screen.getAllByRole('dialog')).toHaveLength(dialogsBefore);
  });

  it('does nothing on T with no lines picked', () => {
    showCode();

    fireEvent.keyDown(document.body, { key: 't' });

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('puts the question box away when other lines are picked', async () => {
    showCode();
    pick(2, 3);
    await userEvent.click(screen.getByRole('button', { name: /Ask a tangent/ }));

    pick(1, 1);

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByRole('toolbar', { name: 'Actions for line 1 of main.rs' })).toBeInTheDocument();
  });

  it('goes back to the actions when the question is cancelled', async () => {
    showCode();
    pick(2, 3);
    await userEvent.click(screen.getByRole('button', { name: /Ask a tangent/ }));

    await userEvent.click(screen.getByRole('button', { name: 'Cancel the question' }));

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByRole('toolbar')).toBeInTheDocument();
  });

  it('shows the new tangent as a card under the lines, takes the lines off, and gives the card the cursor', async () => {
    showCode();
    pick(2, 3);
    await userEvent.click(screen.getByRole('button', { name: /Ask a tangent/ }));
    // Asking puts the tangent in the file's list, as the real hook's cache does.
    h.tangents = [h.created];

    await userEvent.click(screen.getByRole('button', { name: 'Send the question' }));

    const card = screen.getByRole('region', { name: 'Card new' });
    expect(card).toHaveAttribute('data-autofocus', 'true');
    expect(card.closest('.cm-inline-block')).not.toBeNull();
    expect(useExplorerStore.getState().selection).toBeNull();
    expect(screen.queryByRole('toolbar')).not.toBeInTheDocument();
  });

  it('allows tangents on selections longer than 500 lines, and disables asking on blank lines', () => {
    const long = Array.from({ length: 600 }, (_, index) => `line ${index + 1}`).join('\n');
    const { unmount } = showCode({ text: long });

    pick(1, 550);

    expect(screen.getByRole('button', { name: /Ask a tangent/ })).toBeEnabled();
    unmount();

    useExplorerStore.setState({ openPath: PATH, selection: null, highlight: null });
    showCode({ text: '   \n\t\n' });
    pick(1, 2);

    const ask = screen.getByRole('button', { name: /Ask a tangent/ });
    expect(ask).toBeDisabled();
    expect(ask).toHaveAttribute('title', 'The selected lines are blank.');
  });

  it('picks highlighted code text and opens the question box when pressing T while focused in the code view', () => {
    showCode();
    const cmEditor = document.querySelector<HTMLElement>('.cm-editor')!;
    const cmView = EditorView.findFromDOM(cmEditor)!;

    act(() => {
      cmView.dispatch({
        selection: { anchor: cmView.state.doc.line(2).from + 4, head: cmView.state.doc.line(3).to },
        userEvent: 'select.pointer',
      });
      fireEvent.mouseUp(window);
    });

    expect(useExplorerStore.getState().selection).toEqual({ startLine: 2, endLine: 3 });

    cmView.contentDOM.focus();
    fireEvent.keyDown(cmView.contentDOM, { key: 't' });

    expect(screen.getByRole('dialog', { name: 'Ask about lines' })).toBeInTheDocument();
    expect(screen.getByText('asking from 2 for 2')).toBeInTheDocument();
  });

  it('opens the question box on T directly from an active non-pointer text selection in read-only code', () => {
    showCode();
    const cmEditor = document.querySelector<HTMLElement>('.cm-editor')!;
    const cmView = EditorView.findFromDOM(cmEditor)!;

    act(() => {
      cmView.dispatch({
        selection: { anchor: cmView.state.doc.line(2).from, head: cmView.state.doc.line(2).to },
      });
    });

    cmView.contentDOM.focus();
    fireEvent.keyDown(cmView.contentDOM, { key: 't' });

    expect(useExplorerStore.getState().selection).toEqual({ startLine: 2, endLine: 2 });
    expect(screen.getByRole('dialog', { name: 'Ask about lines' })).toBeInTheDocument();
    expect(screen.getByText('asking from 2 for 1')).toBeInTheDocument();
  });
});

describe('ExplorerCode: right-click context menu', () => {
  it('opens a custom context menu on highlighted code with Ask a tangent, Ask in the chat, and Copy', () => {
    const onAskInChat = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    try {
      showCode({ onAskInChat });
      const cmEditor = document.querySelector<HTMLElement>('.cm-editor')!;
      const cmView = EditorView.findFromDOM(cmEditor)!;

      act(() => {
        cmView.dispatch({
          selection: { anchor: cmView.state.doc.line(2).from + 4, head: cmView.state.doc.line(3).from + 8 },
        });
      });

      const line2 = document.querySelectorAll('.cm-line')[1]!;
      const allowed = fireEvent.contextMenu(line2, { clientX: 160, clientY: 140 });
      expect(allowed).toBe(false);

      const menu = screen.getByRole('menu', { name: 'Actions for lines 2–3 of main.rs' });
      const askTangent = within(menu).getByRole('menuitem', { name: /Ask a tangent/ });
      const askChat = within(menu).getByRole('menuitem', { name: 'Ask in the chat' });
      const copy = within(menu).getByRole('menuitem', { name: /Copy/ });

      // First enabled item receives focus and arrow keys move through items.
      expect(askTangent).toHaveFocus();
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
      expect(askChat).toHaveFocus();
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
      expect(copy).toHaveFocus();
      fireEvent.keyDown(menu, { key: 'ArrowUp' });
      expect(askChat).toHaveFocus();

      // Choosing Copy writes the exact highlighted text and closes the menu.
      fireEvent.click(copy);
      expect(writeText).toHaveBeenCalledExactlyOnceWith('run();\n    done');
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();

      // Re-open and choose Ask in the chat.
      fireEvent.contextMenu(line2, { clientX: 160, clientY: 140 });
      fireEvent.click(screen.getByRole('menuitem', { name: 'Ask in the chat' }));
      expect(onAskInChat).toHaveBeenCalledOnce();
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();

      // Re-open and choose Ask a tangent.
      fireEvent.contextMenu(line2, { clientX: 160, clientY: 140 });
      fireEvent.click(screen.getByRole('menuitem', { name: /Ask a tangent/ }));
      expect(screen.queryByRole('menu')).not.toBeInTheDocument();
      expect(screen.getByRole('dialog', { name: 'Ask about lines' })).toBeInTheDocument();
      expect(screen.getByText('asking from 2 for 2')).toBeInTheDocument();
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard);
      else Reflect.deleteProperty(navigator, 'clipboard');
    }
  });

  it('disables Ask a tangent on blank lines, omits Ask in the chat when absent, and dismisses on Escape or outside click', () => {
    showCode({ text: '   \n\t\n' });
    const line1 = document.querySelectorAll('.cm-line')[0]!;

    fireEvent.contextMenu(line1, { clientX: 80, clientY: 90 });
    const menu = screen.getByRole('menu', { name: 'Actions for line 1 of main.rs' });
    const askTangent = within(menu).getByRole('menuitem', { name: /Ask a tangent/ });
    expect(askTangent).toBeDisabled();
    expect(askTangent).toHaveAttribute('title', 'The selected lines are blank.');
    expect(within(menu).queryByRole('menuitem', { name: 'Ask in the chat' })).not.toBeInTheDocument();
    // Copy is the first enabled item, so it gets initial focus.
    expect(within(menu).getByRole('menuitem', { name: /Copy/ })).toHaveFocus();

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();

    fireEvent.contextMenu(line1, { clientX: 80, clientY: 90 });
    expect(screen.getByRole('menu')).toBeInTheDocument();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  });
});
