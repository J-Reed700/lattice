import { createRef } from 'react';

import { act, render, screen } from '@testing-library/react';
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
});
