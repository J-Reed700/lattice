import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  isHintSeen,
  markHintSeen,
  resetHintsForTests,
  SEEN_HINTS_STORAGE_KEY,
  useDiscoverabilityHint,
} from '../hints';

describe('discoverability hints', () => {
  beforeEach(() => {
    resetHintsForTests();
    localStorage.clear();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    resetHintsForTests();
  });

  it('starts visible for unseen hints and tracks each hint independently', () => {
    const reply = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    const code = renderHook(() => useDiscoverabilityHint('explorer.codeTangent'));

    expect(reply.result.current.visible).toBe(true);
    expect(code.result.current.visible).toBe(true);

    act(() => {
      reply.result.current.dismiss();
    });

    expect(reply.result.current.visible).toBe(false);
    expect(code.result.current.visible).toBe(true);
    expect(JSON.parse(localStorage.getItem(SEEN_HINTS_STORAGE_KEY) ?? '[]')).toEqual([
      'chat.replyTangent',
    ]);
  });

  it('hides mounted hooks when markHintSeen is called externally', () => {
    const { result } = renderHook(() => useDiscoverabilityHint('explorer.codeTangent'));
    expect(result.current.visible).toBe(true);

    act(() => {
      markHintSeen('explorer.codeTangent');
    });

    expect(result.current.visible).toBe(false);
    expect(isHintSeen('explorer.codeTangent')).toBe(true);
  });

  it('persists seen hints across remounts and module reloads', async () => {
    const first = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    act(() => {
      first.result.current.dismiss();
    });
    first.unmount();

    const second = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    expect(second.result.current.visible).toBe(false);
    second.unmount();

    vi.resetModules();
    const reloaded = await import('../hints');
    const afterReload = renderHook(() => reloaded.useDiscoverabilityHint('chat.replyTangent'));
    expect(afterReload.result.current.visible).toBe(false);

    const otherAfterReload = renderHook(() => reloaded.useDiscoverabilityHint('explorer.codeTangent'));
    expect(otherAfterReload.result.current.visible).toBe(true);
  });

  it('reacts to cross-tab storage events', () => {
    const { result } = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    expect(result.current.visible).toBe(true);

    localStorage.setItem(SEEN_HINTS_STORAGE_KEY, JSON.stringify(['chat.replyTangent']));
    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: SEEN_HINTS_STORAGE_KEY }));
    });

    expect(result.current.visible).toBe(false);
  });

  it('handles malformed or non-array storage values without throwing', () => {
    localStorage.setItem(SEEN_HINTS_STORAGE_KEY, '{not valid json');
    const broken = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    expect(broken.result.current.visible).toBe(true);
    broken.unmount();

    localStorage.setItem(SEEN_HINTS_STORAGE_KEY, JSON.stringify({ unexpected: true }));
    const wrongShape = renderHook(() => useDiscoverabilityHint('chat.replyTangent'));
    expect(wrongShape.result.current.visible).toBe(true);
  });

  it('degrades gracefully to in-memory dismissal when localStorage throws', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('storage blocked');
    });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('quota exceeded');
    });

    const { result } = renderHook(() => useDiscoverabilityHint('explorer.codeTangent'));
    expect(result.current.visible).toBe(true);

    act(() => {
      result.current.dismiss();
    });

    expect(result.current.visible).toBe(false);
    expect(isHintSeen('explorer.codeTangent')).toBe(true);
  });
});
