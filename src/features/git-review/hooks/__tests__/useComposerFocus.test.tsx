import { useRef } from 'react';

import { act, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useComposerFocus } from '../useComposerFocus';

function Column({ request, composer = true }: { request: number; composer?: boolean }) {
  const host = useRef<HTMLDivElement>(null);
  useComposerFocus(host, request);
  return (
    <div ref={host}>
      <button type="button">Before</button>
      {composer && <textarea aria-label="Message composer" />}
    </div>
  );
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

const composer = () => document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message composer"]');

describe('taking the cursor into the chat', () => {
  it('does nothing until it is asked', () => {
    render(<Column request={0} />);
    expect(document.activeElement).toBe(document.body);
  });

  it('puts the cursor in the composer each time the request counts up', () => {
    const { rerender } = render(<Column request={0} />);
    rerender(<Column request={1} />);
    expect(document.activeElement).toBe(composer());
    (document.activeElement as HTMLElement).blur();

    // The same request again is not a new one: the reader may have moved on.
    rerender(<Column request={1} />);
    expect(document.activeElement).toBe(document.body);

    rerender(<Column request={2} />);
    expect(document.activeElement).toBe(composer());
  });

  it('waits for a composer that is still opening, and takes it when it appears', async () => {
    const { rerender } = render(<Column request={1} composer={false} />);
    expect(document.activeElement).toBe(document.body);
    rerender(<Column request={1} composer />);
    // The observer reports on a microtask.
    await act(async () => {
      await Promise.resolve();
    });
    expect(document.activeElement).toBe(composer());
  });

  it('gives up on a composer that never comes', async () => {
    const { rerender } = render(<Column request={1} composer={false} />);
    await act(async () => {
      vi.advanceTimersByTime(10_001);
    });
    rerender(<Column request={1} composer />);
    await act(async () => {
      await Promise.resolve();
    });
    expect(document.activeElement).toBe(document.body);
  });
});
