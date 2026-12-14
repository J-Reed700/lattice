import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { useVirtualizedBlockReveal } from '../useVirtualizedBlockReveal';

describe('useVirtualizedBlockReveal', () => {
  it('re-issues scrollToIndex across retry frames until variable-height rows converge and mount the target', () => {
    const container = document.createElement('div');
    const containerRef = { current: container };
    const scrollIntoView = vi.fn();
    const onRevealed = vi.fn();
    const pendingFrames: FrameRequestCallback[] = [];

    const originalRaf = globalThis.requestAnimationFrame;
    const originalCancelRaf = globalThis.cancelAnimationFrame;
    globalThis.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      pendingFrames.push(cb);
      return pendingFrames.length;
    });
    globalThis.cancelAnimationFrame = vi.fn();

    let scrollCalls = 0;
    const virtualizer = {
      scrollToIndex: vi.fn(() => {
        scrollCalls += 1;
        // Simulate two initial estimates landing outside overscan before dynamic
        // measurements converge on the third scrollToIndex call.
        if (scrollCalls === 3) {
          const el = document.createElement('div');
          el.dataset.blockKey = 'd-converge';
          el.scrollIntoView = scrollIntoView;
          container.appendChild(el);
        }
      }),
    };

    try {
      renderHook(() =>
        useVirtualizedBlockReveal({
          containerRef,
          reveal: 'd-converge',
          targetIndex: 4_500,
          virtualizer,
          virtualRangeKey: '0:40:41',
          onRevealed,
        }),
      );

      expect(virtualizer.scrollToIndex).toHaveBeenCalledTimes(1);
      expect(onRevealed).not.toHaveBeenCalled();

      // Frame 1: target still unmounted -> re-issues scrollToIndex (call #2).
      act(() => {
        pendingFrames.shift()?.(16);
      });
      expect(virtualizer.scrollToIndex).toHaveBeenCalledTimes(2);
      expect(onRevealed).not.toHaveBeenCalled();

      // Frame 2: re-issues scrollToIndex (call #3) -> mounts target and completes reveal.
      act(() => {
        pendingFrames.shift()?.(32);
      });
      expect(virtualizer.scrollToIndex).toHaveBeenCalledTimes(3);
      expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
      expect(onRevealed).toHaveBeenCalledWith('d-converge');
    } finally {
      globalThis.requestAnimationFrame = originalRaf;
      globalThis.cancelAnimationFrame = originalCancelRaf;
    }
  });

  it('clears the reveal guard and invokes onRevealed on final expiry so clicking the same comment again retries', () => {
    const container = document.createElement('div');
    const containerRef = { current: container };
    const onRevealed = vi.fn();
    const pendingFrames: FrameRequestCallback[] = [];

    const originalRaf = globalThis.requestAnimationFrame;
    const originalCancelRaf = globalThis.cancelAnimationFrame;
    globalThis.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      pendingFrames.push(cb);
      return pendingFrames.length;
    });
    globalThis.cancelAnimationFrame = vi.fn();

    const virtualizer = {
      scrollToIndex: vi.fn(),
    };

    try {
      const { rerender } = renderHook(
        ({ reveal }: { reveal: string | null }) =>
          useVirtualizedBlockReveal({
            containerRef,
            reveal,
            targetIndex: 4_500,
            virtualizer,
            virtualRangeKey: '0:40:41',
            onRevealed,
          }),
        { initialProps: { reveal: 'd-never-mounts' as string | null } },
      );

      // Drain all settle frames without ever mounting the element.
      act(() => {
        while (pendingFrames.length > 0) {
          pendingFrames.shift()?.(16);
        }
      });

      expect(onRevealed).toHaveBeenCalledTimes(1);
      expect(onRevealed).toHaveBeenCalledWith('d-never-mounts');
      const callsAfterFirstAttempt = virtualizer.scrollToIndex.mock.calls.length;
      expect(callsAfterFirstAttempt).toBeGreaterThan(1);

      // Simulate parent clearing reveal after onRevealed, then clicking the same comment again.
      rerender({ reveal: null });
      onRevealed.mockClear();

      const el = document.createElement('div');
      el.dataset.blockKey = 'd-never-mounts';
      const scrollIntoView = vi.fn();
      el.scrollIntoView = scrollIntoView;
      virtualizer.scrollToIndex.mockImplementationOnce(() => {
        container.appendChild(el);
      });

      rerender({ reveal: 'd-never-mounts' });

      expect(virtualizer.scrollToIndex.mock.calls.length).toBe(callsAfterFirstAttempt + 1);
      expect(scrollIntoView).toHaveBeenCalledWith({ block: 'center' });
      expect(onRevealed).toHaveBeenCalledWith('d-never-mounts');
    } finally {
      globalThis.requestAnimationFrame = originalRaf;
      globalThis.cancelAnimationFrame = originalCancelRaf;
    }
  });
});
