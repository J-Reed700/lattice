import { useEffect } from 'react';

import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

import { registerShutdownHold } from '@/lib/shutdownHolds';
import { registerReloadGuard } from '@/shared/runtime/reloadGuard';
import { toast } from '@/stores/toastStore';

import { confirmLeaving } from '../hooks/useUnsavedGuard';
import { dirtyPaths, useBufferStore } from '../stores/bufferStore';
import { flushEditors } from '../stores/editorFlush';

/** Every folder with unsaved work, and the files in it, once the editors have handed over what they hold. */
function unsavedFolders(): Array<readonly [root: string, paths: string[]]> {
  const roots = new Set(
    Object.values(useBufferStore.getState().buffers)
      .filter((buffer) => buffer.draft !== null)
      .map((buffer) => buffer.root),
  );
  return [...roots].map((root) => [root, dirtyPaths(root)] as const);
}

/** Asks about the unsaved files of every folder; returns true once none remain unsaved. */
async function confirmUnsavedForAllFolders(): Promise<boolean> {
  flushEditors();
  for (const [root, paths] of unsavedFolders()) {
    if (!(await confirmLeaving(root, paths))) return false;
  }
  // Something typed while the questions were open is still theirs to decide on.
  return unsavedFolders().length === 0;
}

/** Asks about the unsaved files of each folder, and closes the window once the person has gone on for all of them. */
async function askThenClose(): Promise<void> {
  if (!(await confirmUnsavedForAllFolders())) return;
  try {
    await getCurrentWindow().close();
  } catch (error) {
    toast.error("Couldn't close the window", { message: error instanceof Error ? error.message : String(error) });
  }
}

/**
 * Keeps the window from closing on unsaved file edits. The app closes through
 * a handshake with its native side: a close or a quit waits on the renderer,
 * which first asks every shutdown hold in `@/lib/shutdownHolds` whether it is
 * keeping the app open on purpose. This is one: while any buffer holds work it
 * says so, and asks what to do with it, the way leaving a page does. The
 * handshake is answered "not now" at once, so the question is not behind its
 * "saving" cover; once the person has saved or discarded the work, the window
 * is closed again and the handshake finds no hold. It covers the whole app, so
 * the questions are for every folder at once, whichever screen is showing.
 *
 * A reload (an error screen's Reload, or the page in a browser) drops the
 * buffers without closing anything. In-app Reload buttons go through
 * `@/shared/runtime/reloadGuard`, which asks this guard first even on macOS
 * WKWebView (where `beforeunload` cancellation is ignored); `beforeunload` is
 * also hooked for browser reloads and WebView2.
 *
 * Mount it once at the app root, beside `FileEditDialogs`. Outside the desktop
 * app there is no native close to hold.
 */
export function WindowCloseGuard() {
  useEffect(() => {
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      flushEditors();
      if (unsavedFolders().length > 0) event.preventDefault();
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    return () => window.removeEventListener('beforeunload', onBeforeUnload);
  }, []);
  useEffect(() => registerReloadGuard(confirmUnsavedForAllFolders), []);
  useEffect(() => {
    if (!isTauri()) return;
    let asking = false;
    return registerShutdownHold(() => {
      flushEditors();
      if (unsavedFolders().length === 0) return false;
      // A close asked for again while the question is open does not ask it twice.
      if (!asking) {
        asking = true;
        void askThenClose().finally(() => {
          asking = false;
        });
      }
      return true;
    });
  }, []);

  return null;
}
