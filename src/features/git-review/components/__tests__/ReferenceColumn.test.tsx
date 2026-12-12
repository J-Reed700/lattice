import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';

import '@/tests/interactionDom';

import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ReferenceColumn, type ReferenceColumnProps } from '../ReferenceColumn';

const mocks = vi.hoisted(() => ({ useReferenceText: vi.fn() }));
vi.mock('../../api/chat', () => ({ useReferenceText: mocks.useReferenceText }));

const SOURCE = ['fn first() {}', 'fn second() {', '    1 + 1', '}', 'fn last() {}'].join('\n');
const initialView = useReviewViewStore.getInitialState();

function show(overrides: Partial<ReferenceColumnProps> = {}) {
  const onClose = vi.fn();
  const props: ReferenceColumnProps = {
    request: { source: { kind: 'commit', commit: 'd4e5f6a1b2c3', path: 'src/lib/a.rs' }, lines: null, nonce: 1 },
    reviewId: 'r1',
    root: '/code/lattice',
    onClose,
    ...overrides,
  };
  const view = render(
    <TooltipProvider delayDuration={0}>
      <ReferenceColumn {...props} />
    </TooltipProvider>,
  );
  return { ...view, onClose, props };
}

const lineClass = (line: number) => document.querySelectorAll('.cm-line')[line - 1]?.className ?? '';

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

beforeEach(() => {
  mocks.useReferenceText.mockReset().mockReturnValue({ status: 'ready', text: SOURCE, message: null });
  useReviewViewStore.setState(initialView, true);
});

describe('a read-only column', () => {
  it('is titled with the version it shows, and says it is read-only', () => {
    show();
    const column = screen.getByRole('region', { name: 'a.rs at d4e5f6a' });
    expect(column).toHaveTextContent('a.rs at d4e5f6a');
    expect(column).toHaveTextContent('Read-only');
    expect(screen.getByTitle('src/lib/a.rs')).toBeInTheDocument();
  });

  it('shows the text, numbered', () => {
    show();
    expect(document.querySelector('.cm-content')).toHaveTextContent('fn second() {');
    expect(document.querySelector('.cm-lineNumbers')).toBeInTheDocument();
    expect(screen.getByLabelText('Contents of src/lib/a.rs')).toHaveAttribute('tabindex', '0');
  });

  it('is closed with its ✕', async () => {
    const user = userEvent.setup();
    const { onClose } = show();
    await user.click(screen.getByRole('button', { name: 'Close this column' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('reads the version the reference names, with the diff options the columns use', () => {
    show({ request: { source: { kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' }, lines: null, nonce: 1 } });
    expect(mocks.useReferenceText).toHaveBeenCalledWith(
      { kind: 'snapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' },
      { reviewId: 'r1', root: '/code/lattice', options: { whitespace: 'ignoreTrailing', eol: 'normalize' } },
    );
  });
});

describe('the lines the answer pointed at', () => {
  it('are marked, and the rest are not', async () => {
    show({ request: { source: { kind: 'disk', path: 'src/a.rs' }, lines: { first: 2, last: 3 }, nonce: 1 } });
    await waitFor(() => expect(lineClass(2)).toContain('cm-review-reference'));
    expect(lineClass(3)).toContain('cm-review-reference');
    expect(lineClass(1)).not.toContain('cm-review-reference');
    expect(lineClass(4)).not.toContain('cm-review-reference');
  });

  it('move when another reference to the same file is clicked, and go for one to the whole file', async () => {
    const source = { kind: 'disk', path: 'src/a.rs' } as const;
    const { rerender, props } = show({ request: { source, lines: { first: 2, last: 2 }, nonce: 1 } });
    await waitFor(() => expect(lineClass(2)).toContain('cm-review-reference'));
    const next = (request: ReferenceColumnProps['request']) =>
      rerender(
        <TooltipProvider delayDuration={0}>
          <ReferenceColumn {...props} request={request} />
        </TooltipProvider>,
      );
    next({ source, lines: { first: 5, last: 5 }, nonce: 2 });
    await waitFor(() => expect(lineClass(5)).toContain('cm-review-reference'));
    expect(lineClass(2)).not.toContain('cm-review-reference');
    next({ source, lines: null, nonce: 3 });
    await waitFor(() => expect(lineClass(5)).not.toContain('cm-review-reference'));
  });
});

describe('while there is no text to show', () => {
  it('says the file is being read', () => {
    mocks.useReferenceText.mockReturnValue({ status: 'loading' });
    show();
    expect(screen.getByRole('status')).toHaveTextContent('Reading the file…');
    expect(document.querySelector('.cm-editor')).not.toBeInTheDocument();
  });

  it('says why it could not be read', () => {
    mocks.useReferenceText.mockReturnValue({ status: 'error', message: 'That commit is not in this repository.' });
    show();
    expect(screen.getByRole('alert')).toHaveTextContent('That commit is not in this repository.');
  });

  it('says why a file has no lines to show', () => {
    mocks.useReferenceText.mockReturnValue({ status: 'ready', text: null, message: "That file didn't exist in that version." });
    show();
    expect(screen.getByText("That file didn't exist in that version.")).toBeInTheDocument();
    expect(document.querySelector('.cm-editor')).not.toBeInTheDocument();
  });
});
