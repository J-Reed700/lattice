import { useCallback, useEffect, useRef, useState } from 'react';

import { isTauri } from '@tauri-apps/api/core';
import { emit, listen } from '@tauri-apps/api/event';

import { flushPendingSaves } from '@/lib/pendingSaves';
import { heldForShutdown } from '@/lib/shutdownHolds';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

const acknowledge = handleAsyncEvent((requestId: number) => emit('lattice:shutdown-acknowledged', { requestId }));

/** Install before making the editor available; native quit waits for this reply. */
export function useNativeShutdown() {
  const [ready, setReady] = useState(!isTauri());
  const [isQuitting, setIsQuitting] = useState(false);
  const [canCancelQuit, setCanCancelQuit] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const activeRequest = useRef<{ requestId: number } | null>(null);

  const cancelQuit = useCallback(async () => {
    const pending = activeRequest.current;
    if (pending === null) return;
    const { requestId } = pending;
    // Invalidate before IPC so a late save completion cannot approve this quit.
    activeRequest.current = null;
    setIsQuitting(false);
    setCanCancelQuit(false);
    try {
      await emit('lattice:shutdown-response', { requestId, saved: false });
    } catch {
      setError('Could not cancel the quit request. Your work is still open.');
    }
  }, []);

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<number>('lattice:shutdown-requested', handleAsyncEvent(async ({ payload: requestId }) => {
      if (disposed) return;
      // Native gives up on a window that does not say it got the request, and then waits as long as the save takes.
      // A repeat of a request already being answered is acknowledged too.
      acknowledge(requestId);
      if (activeRequest.current !== null) return;
      const attempt = { requestId };
      activeRequest.current = attempt;
      // Page titles and other draft fields commit on blur. Commit them before
      // the save snapshot, rather than relying on the later inert render to
      // remove focus after we've already acknowledged the quit request.
      if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
      // A feature that asks the person first (unsaved file edits) keeps the app open on purpose. It is answered at
      // once, with no "saving" cover over its question and no error, and nothing is saved: once the question is
      // settled the close is asked for again.
      if (heldForShutdown()) {
        setError(null);
        try {
          await emit('lattice:shutdown-response', { requestId, saved: false });
        } catch {
          setError('Could not finish quitting. Your work is still open. Try again.');
        } finally {
          if (activeRequest.current === attempt) activeRequest.current = null;
        }
        return;
      }
      setIsQuitting(true);
      setCanCancelQuit(true);
      setError(null);
      const saved = await flushPendingSaves();
      if (disposed || activeRequest.current !== attempt) return;
      setCanCancelQuit(false);
      try {
        await emit('lattice:shutdown-response', { requestId, saved });
        if (!saved) {
          setError('Could not save your work. The app is still open. Try saving again before quitting.');
          setIsQuitting(false);
        }
      } catch {
        setError('Could not finish quitting. Your work is still open. Try again.');
        setIsQuitting(false);
      } finally {
        if (activeRequest.current === attempt) activeRequest.current = null;
      }
    })).then(async (stop) => {
      if (disposed) { stop(); return; }
      unlisten = stop;
      await emit('lattice:renderer-ready');
      if (!disposed) setReady(true);
    }).catch(() => {
      if (!disposed) setError('Could not connect safe shutdown. Restart Lattice before editing.');
    });
    return () => { disposed = true; unlisten?.(); };
  }, []);

  return { ready, isQuitting, error, cancelQuit, canCancelQuit };
}
