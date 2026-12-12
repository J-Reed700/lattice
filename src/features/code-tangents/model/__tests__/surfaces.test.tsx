import { renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { registerCodeTangentSurface, surfaceFor, useCodeTangentSurface, type CodeTangentSurface } from '../surfaces';

const surface = (root: string, reviewId: string | null, thread: string | null): CodeTangentSurface => ({
  root,
  reviewId,
  threadId: () => thread,
});

describe('the screens that hold code tangents', () => {
  it('knows a screen by its repository and review until it goes', () => {
    const unregister = registerCodeTangentSurface(surface('/a', null, 't-a'));
    registerCodeTangentSurface(surface('/a', 'r1', 't-review'))();

    expect(surfaceFor('/a', null)?.threadId()).toBe('t-a');
    expect(surfaceFor('/a', 'r1')).toBeUndefined();
    expect(surfaceFor('/b', null)).toBeUndefined();

    unregister();
    expect(surfaceFor('/a', null)).toBeUndefined();
  });

  it('lets the newest screen answer, and leaves it be when an older one goes', () => {
    const older = registerCodeTangentSurface(surface('/a', null, 'older'));
    const newer = registerCodeTangentSurface(surface('/a', null, 'newer'));

    older();
    expect(surfaceFor('/a', null)?.threadId()).toBe('newer');

    newer();
    expect(surfaceFor('/a', null)).toBeUndefined();
  });
});

describe('useCodeTangentSurface', () => {
  it('registers the screen while it is open, and asks for the thread as it is then', () => {
    let thread: string | null = 'first';
    const { rerender, unmount } = renderHook(
      ({ id }) => useCodeTangentSurface({ root: '/hook', reviewId: null, threadId: () => id }),
      { initialProps: { id: thread } },
    );
    expect(surfaceFor('/hook', null)?.threadId()).toBe('first');

    thread = 'second';
    rerender({ id: thread });
    expect(surfaceFor('/hook', null)?.threadId()).toBe('second');

    unmount();
    expect(surfaceFor('/hook', null)).toBeUndefined();
  });

  it('registers nothing without a screen to show, and moves with the repository', () => {
    const { rerender } = renderHook(
      ({ root }: { root: string | null }) =>
        useCodeTangentSurface(root ? { root, reviewId: 'r9', threadId: () => 'a-thread' } : null),
      { initialProps: { root: null as string | null } },
    );
    expect(surfaceFor('/one', 'r9')).toBeUndefined();

    rerender({ root: '/one' });
    expect(surfaceFor('/one', 'r9')).toBeDefined();

    rerender({ root: '/two' });
    expect(surfaceFor('/one', 'r9')).toBeUndefined();
    expect(surfaceFor('/two', 'r9')).toBeDefined();
  });
});
