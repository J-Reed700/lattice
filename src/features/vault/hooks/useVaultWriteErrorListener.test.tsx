import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { toast, useToastStore } from '@/stores/toastStore';

import { useVaultWriteErrorListener } from './useVaultWriteErrorListener';

const events = vi.hoisted(() => ({
  listen: vi.fn(),
  unlisten: vi.fn(),
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: events.listen }));

beforeEach(() => {
  events.handlers.clear();
  events.unlisten.mockReset();
  events.listen.mockReset().mockImplementation(async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return events.unlisten;
  });
  vi.spyOn(toast, 'error');
  vi.spyOn(toast, 'warning');
});
afterEach(() => vi.restoreAllMocks());

describe('useVaultWriteErrorListener', () => {
  it('keeps a mirror failure on screen until dismissed, saying the note itself was saved', async () => {
    const { unmount } = renderHook(() => useVaultWriteErrorListener());
    await waitFor(() => expect(events.handlers.has('vault:write-error')).toBe(true));
    await waitFor(() => expect(events.handlers.has('vault:watcher-error')).toBe(true));
    await waitFor(() => expect(events.handlers.has('vault:rescan-blocked')).toBe(true));
    act(() => events.handlers.get('vault:write-error')!({ payload: { target: '/vault/bread.md', error: 'disk full' } }));
    expect(toast.error).toHaveBeenCalledWith('Note saved, but vault mirror failed', { message: 'disk full\n\nFile: /vault/bread.md', duration: 0 });
    unmount();
    expect(events.unlisten).toHaveBeenCalledTimes(3);
  });

  it('surfaces vault:watcher-error and vault:rescan-blocked events as persistent toasts', async () => {
    renderHook(() => useVaultWriteErrorListener());
    await waitFor(() => expect(events.handlers.has('vault:watcher-error')).toBe(true));
    await waitFor(() => expect(events.handlers.has('vault:rescan-blocked')).toBe(true));

    act(() => events.handlers.get('vault:watcher-error')!({ payload: { error: 'watch limit reached' } }));
    expect(toast.error).toHaveBeenCalledWith('Vault folder watcher error', {
      message: 'watch limit reached',
      duration: 0,
    });

    act(() =>
      events.handlers.get('vault:rescan-blocked')!({
        payload: { reason: 'Too many notes missing from disk', candidates: 8, totalRows: 10 },
      }),
    );
    expect(toast.warning).toHaveBeenCalledWith('Vault rescan paused deletions', {
      message: 'Too many notes missing from disk (8 of 10 notes would be removed).',
      duration: 0,
    });
  });

  it('updates the one blocked-rescan toast on each rescan, and shows a new one once it is dismissed', async () => {
    useToastStore.getState().dismissAll();
    renderHook(() => useVaultWriteErrorListener());
    await waitFor(() => expect(events.handlers.has('vault:rescan-blocked')).toBe(true));
    const blocked = (candidates: number) =>
      act(() => events.handlers.get('vault:rescan-blocked')!({ payload: { reason: 'Too many notes missing', candidates, totalRows: 10 } }));
    blocked(8);
    blocked(9);
    const shown = useToastStore.getState().toasts;
    expect(shown.map((item) => item.message)).toEqual(['Too many notes missing (9 of 10 notes would be removed).']);
    act(() => useToastStore.getState().dismissToast(shown[0]!.id));
    blocked(7);
    expect(useToastStore.getState().toasts).toHaveLength(1);
    act(() => useToastStore.getState().dismissAll());
  });

  it('ignores a malformed payload', async () => {
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    renderHook(() => useVaultWriteErrorListener());
    await waitFor(() => expect(events.handlers.has('vault:write-error')).toBe(true));
    await waitFor(() => expect(events.handlers.has('vault:watcher-error')).toBe(true));
    await waitFor(() => expect(events.handlers.has('vault:rescan-blocked')).toBe(true));
    act(() => events.handlers.get('vault:write-error')!({ payload: { target: 3 } }));
    act(() => events.handlers.get('vault:watcher-error')!({ payload: { error: 42 } }));
    act(() => events.handlers.get('vault:rescan-blocked')!({ payload: { reason: 'missing fields' } }));
    expect(toast.error).not.toHaveBeenCalled();
    expect(toast.warning).not.toHaveBeenCalled();
    expect(error).toHaveBeenCalledWith('[useVaultWriteErrorListener] payload validation failed:', expect.anything());
  });

  it('drops a subscription that lands after unmount, and logs one that fails', async () => {
    let attach!: (unlisten: () => void) => void;
    events.listen.mockReturnValueOnce(new Promise((resolve) => { attach = resolve; }));
    const { unmount } = renderHook(() => useVaultWriteErrorListener());
    unmount();
    const late = vi.fn();
    await act(async () => { attach(late); });
    expect(late).toHaveBeenCalledTimes(1);

    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    events.listen.mockRejectedValueOnce(new Error('event bus closed'));
    renderHook(() => useVaultWriteErrorListener());
    await waitFor(() => expect(error).toHaveBeenCalledWith('[useVaultWriteErrorListener] failed to subscribe:', expect.any(Error)));
  });
});
