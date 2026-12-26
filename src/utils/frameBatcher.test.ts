import { afterEach, describe, expect, it, vi } from 'vitest';

import { createFrameBatcher } from './frameBatcher';

describe('createFrameBatcher', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it('flushes the final queued update and cancels its fallback timer', () => {
    vi.useFakeTimers();
    let pending = '';
    let rendered = '';
    const batcher = createFrameBatcher(() => {
      rendered += pending;
      pending = '';
    }, 100);
    pending += 'final ';
    batcher.schedule();
    pending += 'answer';
    batcher.schedule();
    batcher.flush();
    batcher.cancel();
    expect(rendered).toBe('final answer');
    vi.advanceTimersByTime(200);
    expect(rendered).toBe('final answer');
  });

  it('cancels a pending frame when its owner unmounts', () => {
    vi.useFakeTimers();
    const update = vi.fn();
    const batcher = createFrameBatcher(update, 100);
    batcher.schedule();
    batcher.cancel();
    vi.advanceTimersByTime(200);
    expect(update).not.toHaveBeenCalled();
  });

  it('uses the timeout when animation frames are unavailable', () => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', undefined);
    const update = vi.fn();
    const batcher = createFrameBatcher(update, 100);
    batcher.schedule();
    vi.advanceTimersByTime(99);
    expect(update).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(update).toHaveBeenCalledTimes(1);
  });

  it('throttles subsequent flushes to minIntervalMs while flushing immediately on demand', () => {
    vi.useFakeTimers();
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => setTimeout(() => cb(Date.now()), 16));
    vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id));
    const update = vi.fn();
    const batcher = createFrameBatcher(update, 100, 70);

    // First token flushes on the next animation frame.
    batcher.schedule();
    vi.advanceTimersByTime(16);
    expect(update).toHaveBeenCalledTimes(1);

    // Subsequent tokens within 70ms are deferred until minIntervalMs elapses.
    batcher.schedule();
    vi.advanceTimersByTime(50);
    expect(update).toHaveBeenCalledTimes(1);

    vi.advanceTimersByTime(40);
    expect(update).toHaveBeenCalledTimes(2);

    // Explicit flush bypasses the throttle window.
    batcher.schedule();
    batcher.flush();
    expect(update).toHaveBeenCalledTimes(3);
  });
});
