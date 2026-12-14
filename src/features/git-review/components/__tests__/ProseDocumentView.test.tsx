import { createRef } from 'react';

import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { ProseDocumentView } from '../ProseDocumentView';

import type { DiffViewHandle } from '../DiffView';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div data-testid="rendered-markdown">{content}</div>,
}));

describe('ProseDocumentView', () => {
  it('renders calm prose lines without diff markers and selects single lines and Shift+click ranges', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onAdd = vi.fn();

    render(
      <ProseDocumentView
        path="docs/proposal.txt"
        text={'First paragraph.\nSecond paragraph.\nThird paragraph.\n'}
        selection={null}
        onSelect={onSelect}
        onAdd={onAdd}
      />,
    );

    expect(screen.getByText('First paragraph.')).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: 'Rendered' })).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Select line 1' }));
    expect(onSelect).toHaveBeenLastCalledWith({ path: 'docs/proposal.txt', side: 'head', startLine: 1, lineCount: 1 });

    await user.keyboard('{Shift>}');
    await user.click(screen.getByRole('button', { name: 'Select line 3' }));
    await user.keyboard('{/Shift}');
    expect(onSelect).toHaveBeenLastCalledWith({ path: 'docs/proposal.txt', side: 'head', startLine: 1, lineCount: 3 });

    await user.click(screen.getByRole('button', { name: 'Add comment on line 2' }));
    expect(onAdd).toHaveBeenCalledWith({ path: 'docs/proposal.txt', side: 'head', startLine: 2, lineCount: 1 });
  });

  it('offers a Rendered / Lines toggle for Markdown documents and renders inline discussion blocks', async () => {
    const user = userEvent.setup();

    render(
      <ProseDocumentView
        path="draft.md"
        text={'# Title\n\nBody paragraph.\n'}
        selection={{ path: 'draft.md', side: 'head', startLine: 3, lineCount: 1 }}
        onSelect={vi.fn()}
        floating={{ node: <div data-testid="floating-bar">Actions</div>, room: 40 }}
        blocks={[
          {
            key: 'd1',
            side: 'head',
            startLine: 3,
            endLine: 3,
            note: null,
            content: <div data-testid="discussion-card">Great point here</div>,
          },
        ]}
      />,
    );

    expect(screen.getByTestId('floating-bar')).toBeInTheDocument();
    expect(screen.getByTestId('discussion-card')).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: 'Rendered' }));
    expect(screen.getByTestId('rendered-markdown')).toHaveTextContent('# Title');
    expect(screen.getByTestId('discussion-card')).toBeInTheDocument();
  });

  it('switches from Rendered mode back to Lines and scrolls to the requested line on revealLines', async () => {
    const user = userEvent.setup();
    const ref = createRef<DiffViewHandle>();
    const scrollIntoView = vi.fn();
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;

    try {
      render(
        <ProseDocumentView
          ref={ref}
          path="draft.md"
          text={'# Title\n\nTarget paragraph.\n'}
          selection={null}
          onSelect={vi.fn()}
        />,
      );

      await user.click(screen.getByRole('tab', { name: 'Rendered' }));
      expect(screen.getByTestId('rendered-markdown')).toBeInTheDocument();
      expect(document.querySelector('[data-prose-line="3"]')).toBeNull();

      act(() => {
        ref.current?.revealLines('head', 3);
      });

      await waitFor(() => {
        const line3 = document.querySelector('[data-prose-line="3"]');
        expect(line3).not.toBeNull();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
      });
    } finally {
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  it('virtualizes large documents so only a viewport slice is mounted in the DOM', () => {
    const ref = createRef<DiffViewHandle>();
    const bigText = Array.from({ length: 5_000 }, (_, i) => `Paragraph line ${i + 1}`).join('\n');

    render(
      <ProseDocumentView
        ref={ref}
        path="book.txt"
        text={bigText}
        selection={null}
        onSelect={vi.fn()}
      />,
    );

    const renderedLines = document.querySelectorAll('[data-prose-line]');
    expect(renderedLines.length).toBeGreaterThan(0);
    expect(renderedLines.length).toBeLessThan(200);

    // revealLines scrolls via virtualizer without throwing on distant lines.
    expect(() => {
      act(() => {
        ref.current?.revealLines('head', 4_500);
      });
    }).not.toThrow();
  });

  it('reveals an off-screen comment in a long virtualized document once mounted, and supports repeated clicks', async () => {
    const bigText = Array.from({ length: 5_000 }, (_, i) => `Paragraph line ${i + 1}`).join('\n');
    const blocks = [
      {
        key: 'd-deep',
        side: 'head' as const,
        startLine: 4_500,
        endLine: 4_500,
        note: null,
        content: <div data-testid="deep-comment">Deep discussion at line 4500</div>,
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
        <ProseDocumentView
          path="book.md"
          text={bigText}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal={null}
          onRevealed={onRevealed}
        />,
      );

      // Target row 4500 is NOT initially mounted.
      expect(document.querySelector('[data-block-key="d-deep"]')).toBeNull();

      // Provide layout dimensions in jsdom so @tanstack/react-virtual's
      // getMaxScrollOffset() (scrollHeight - clientHeight) does not clamp scrollToIndex to 0.
      const scroller = screen.getByTestId('prose-document-view').querySelector<HTMLElement>('.overflow-y-auto');
      expect(scroller).not.toBeNull();
      if (scroller) {
        Object.defineProperty(scroller, 'clientHeight', { configurable: true, value: 800 });
        Object.defineProperty(scroller, 'scrollHeight', {
          configurable: true,
          get() {
            const spacer = scroller.querySelector<HTMLElement>('[role="document"] > div');
            return spacer ? Number.parseFloat(spacer.style.height || '0') : 0;
          },
        });
      }

      // First jump to the deep comment.
      rerender(
        <ProseDocumentView
          path="book.md"
          text={bigText}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal="d-deep"
          onRevealed={onRevealed}
        />,
      );

      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-deep"]')).not.toBeNull();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
        expect(onRevealed).toHaveBeenCalledWith('d-deep');
      });

      // Simulate parent clearing reveal after onRevealed, then user scrolling back to top.
      rerender(
        <ProseDocumentView
          path="book.md"
          text={bigText}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal={null}
          onRevealed={onRevealed}
        />,
      );
      act(() => {
        if (!scroller) return;
        scroller.scrollTop = 0;
        scroller.dispatchEvent(new Event('scroll'));
      });
      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-deep"]')).toBeNull();
      });

      scrollIntoView.mockClear();
      onRevealed.mockClear();

      // Second click on the exact same comment must also scroll, mount, and invoke onRevealed.
      rerender(
        <ProseDocumentView
          path="book.md"
          text={bigText}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal="d-deep"
          onRevealed={onRevealed}
        />,
      );

      await waitFor(() => {
        expect(document.querySelector('[data-block-key="d-deep"]')).not.toBeNull();
        expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
        expect(onRevealed).toHaveBeenCalledWith('d-deep');
      });
    } finally {
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
      HTMLElement.prototype.scrollTo = originalScrollTo;
    }
  });

  it('switches from Rendered mode back to Lines when revealing a comment', async () => {
    const user = userEvent.setup();
    const scrollIntoView = vi.fn();
    const originalScrollIntoView = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;

    try {
      const onRevealed = vi.fn();
      const blocks = [
        {
          key: 'd-rendered',
          side: 'head' as const,
          startLine: 3,
          endLine: 3,
          note: null,
          content: <div data-testid="rendered-comment">Inline comment</div>,
        },
      ];
      const { rerender } = render(
        <ProseDocumentView
          path="draft.md"
          text={'# Heading\n\nTarget paragraph.\n'}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal={null}
          onRevealed={onRevealed}
        />,
      );

      await user.click(screen.getByRole('tab', { name: 'Rendered' }));
      expect(screen.getByTestId('rendered-markdown')).toBeInTheDocument();

      rerender(
        <ProseDocumentView
          path="draft.md"
          text={'# Heading\n\nTarget paragraph.\n'}
          selection={null}
          onSelect={vi.fn()}
          blocks={blocks}
          reveal="d-rendered"
          onRevealed={onRevealed}
        />,
      );

      await waitFor(() => {
        expect(screen.queryByTestId('rendered-markdown')).not.toBeInTheDocument();
        expect(document.querySelector('[data-prose-line="3"]')).not.toBeNull();
        expect(onRevealed).toHaveBeenCalledWith('d-rendered');
      });
    } finally {
      HTMLElement.prototype.scrollIntoView = originalScrollIntoView;
    }
  });
});
