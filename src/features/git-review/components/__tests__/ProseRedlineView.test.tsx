import { createRef } from 'react';

import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { ProseRedlineView } from '../ProseRedlineView';

import type { DiffViewHandle } from '../DiffView';

describe('ProseRedlineView', () => {
  const base = 'Payment is due within 30 days.\nLegacy clause.\nFinal line.\n';
  const head = 'Payment is due within 60 days.\nFinal line.\n';
  const diff = {
    changes: [{ old: { start: 1, count: 2 }, new: { start: 1, count: 1 }, inline: [] }],
    added: 1,
    removed: 2,
    whitespaceOnly: false,
  };

  it('renders word-level insertions and deletions with semantic ins/del elements', () => {
    render(
      <ProseRedlineView
        path="agreement.md"
        base={base}
        head={head}
        diff={diff}
        selection={null}
        onSelect={vi.fn()}
      />,
    );

    const deleted = screen.getByText('30');
    const inserted = screen.getByText('60');
    expect(deleted.tagName).toBe('DEL');
    expect(inserted.tagName).toBe('INS');
    expect(screen.getByText('Legacy clause.').tagName).toBe('DEL');
    expect(screen.getByText('Final line.')).toBeInTheDocument();
  });

  it('anchors selections to head lines and pure deletions to base lines, and renders inline discussion blocks', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onAdd = vi.fn();

    render(
      <ProseRedlineView
        path="agreement.md"
        base={base}
        head={head}
        diff={diff}
        selection={{ path: 'agreement.md', side: 'head', startLine: 1, lineCount: 1 }}
        onSelect={onSelect}
        onAdd={onAdd}
        floating={{ node: <div data-testid="selection-bar">Selection actions</div>, room: 40 }}
        blocks={[
          {
            key: 'd-base',
            side: 'base',
            startLine: 2,
            endLine: 2,
            note: null,
            content: <div data-testid="deleted-discussion">Why remove this clause?</div>,
          },
        ]}
      />,
    );

    expect(screen.getByTestId('selection-bar')).toBeInTheDocument();
    expect(screen.getByTestId('deleted-discussion')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Select base line 2' }));
    expect(onSelect).toHaveBeenLastCalledWith({ path: 'agreement.md', side: 'base', startLine: 2, lineCount: 1 });

    await user.click(screen.getByRole('button', { name: 'Add comment on head line 2' }));
    expect(onAdd).toHaveBeenCalledWith({ path: 'agreement.md', side: 'head', startLine: 2, lineCount: 1 });
  });

  it('virtualizes large redlines so only a viewport slice is mounted in the DOM', () => {
    const ref = createRef<DiffViewHandle>();
    const largeBase = Array.from({ length: 5_000 }, (_, i) => `Clause ${i + 1} original`).join('\n');
    const largeHead = Array.from({ length: 5_000 }, (_, i) =>
      i === 4_500 ? `Clause ${i + 1} revised` : `Clause ${i + 1} original`,
    ).join('\n');
    const largeDiff = {
      changes: [{ old: { start: 4_501, count: 1 }, new: { start: 4_501, count: 1 }, inline: [] }],
      added: 1,
      removed: 1,
      whitespaceOnly: false,
    };

    render(
      <ProseRedlineView
        ref={ref}
        path="long-agreement.md"
        base={largeBase}
        head={largeHead}
        diff={largeDiff}
        selection={null}
        onSelect={vi.fn()}
      />,
    );

    const renderedRows = document.querySelectorAll('[data-redline-key]');
    expect(renderedRows.length).toBeGreaterThan(0);
    expect(renderedRows.length).toBeLessThan(200);

    expect(() => {
      act(() => {
        ref.current?.revealLines('head', 4_501);
      });
    }).not.toThrow();
  });

  it('reveals an off-screen comment in a long virtualized redline once mounted, and supports repeated clicks', async () => {
    const largeBase = Array.from({ length: 5_000 }, (_, i) => `Clause ${i + 1} original`).join('\n');
    const largeHead = Array.from({ length: 5_000 }, (_, i) =>
      i === 4_500 ? `Clause ${i + 1} revised` : `Clause ${i + 1} original`,
    ).join('\n');
    const largeDiff = {
      changes: [{ old: { start: 4_501, count: 1 }, new: { start: 4_501, count: 1 }, inline: [] }],
      added: 1,
      removed: 1,
      whitespaceOnly: false,
    };
    const blocks = [
      {
        key: 'd-redline-deep',
        side: 'head' as const,
        startLine: 4_501,
        endLine: 4_501,
        note: null,
        content: <div data-testid="deep-redline-comment">Check revised clause 4501</div>,
      },
    ];

    const scrollIntoView = vi.fn();
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const originalScrollTo = HTMLElement.prototype.scrollTo;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;
    HTMLElement.prototype.scrollTo = function (this: HTMLElement, optionsOrX?: ScrollToOptions | number, y?: number) {
      const top = typeof optionsOrX === 'number' ? (y ?? 0) : (optionsOrX?.top ?? 0);
      queueMicrotask(() => {
        this.scrollTop = top;
        this.dispatchEvent(new Event('scroll'));
      });
    };

    try {
      const onRevealed = vi.fn();
      const { rerender } = render(
        <ProseRedlineView
          path="long-agreement.md"
          base={largeBase}
          head={largeHead}
          diff={largeDiff}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal={null}
          onRevealed={onRevealed}
        />,
      );

      // Row 4501 is NOT initially mounted.
      expect(document.querySelector('[data-block-key="d-redline-deep"]')).toBeNull();

      // Provide layout dimensions in jsdom so @tanstack/react-virtual's
      // getMaxScrollOffset() (scrollHeight - clientHeight) does not clamp scrollToIndex to 0.
      const scroller = screen.getByTestId('prose-redline-view');
      Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 800 });
      Object.defineProperty(scroller, 'scrollHeight', {
        configurable: true,
        get() {
          const spacer = scroller.querySelector<HTMLElement>('[role="document"] > div');
          return spacer ? Number.parseFloat(spacer.style.height || '0') : 0;
        },
      });

      rerender(
        <ProseRedlineView
          path="long-agreement.md"
          base={largeBase}
          head={largeHead}
          diff={largeDiff}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal="d-redline-deep"
          onRevealed={onRevealed}
        />,
      );

      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-redline-deep"]')).not.toBeNull();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
        expect(onRevealed).toHaveBeenCalledWith('d-redline-deep');
      });

      // Clear reveal, scroll back to top so row unmounts, and jump to the same comment a second time.
      rerender(
        <ProseRedlineView
          path="long-agreement.md"
          base={largeBase}
          head={largeHead}
          diff={largeDiff}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal={null}
          onRevealed={onRevealed}
        />,
      );
      act(() => {
        scroller.scrollTop = 0;
        scroller.dispatchEvent(new Event('scroll'));
      });
      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-redline-deep"]')).toBeNull();
      });

      scrollIntoView.mockClear();
      onRevealed.mockClear();

      rerender(
        <ProseRedlineView
          path="long-agreement.md"
          base={largeBase}
          head={largeHead}
          diff={largeDiff}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal="d-redline-deep"
          onRevealed={onRevealed}
        />,
      );

      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-redline-deep"]')).not.toBeNull();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
        expect(onRevealed).toHaveBeenCalledWith('d-redline-deep');
      });
    } finally {
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
      HTMLElement.prototype.scrollTo = originalScrollTo;
    }
  });
});
