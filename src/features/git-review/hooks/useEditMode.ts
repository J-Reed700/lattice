import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

import { dirtyPaths, useDirtyPaths, useUnsavedGuard } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { editBlockedReason } from '../model/editability';
import { flushColumnEdits, useEditViewStore } from '../stores/editViewStore';

export interface UseEditModeInput {
  /** `undefined` while the review is being read. */
  review: Wire.GitReviewDto | undefined;
  /** Reads the round again, and resolves once it is read. */
  refresh: () => Promise<unknown>;
  /** Reads the review again for whether the repository has moved on from its round. */
  recheck: () => Promise<Wire.GitReviewDto | undefined>;
}

export interface EditMode {
  editing: boolean;
  /** Turning it on is under way: the round is read again first. */
  entering: boolean;
  /** Why it can't be turned on, in words; `null` when it can. */
  blocked: string | null;
  /** Some file has text that is not saved. */
  dirty: boolean;
  /** Turns Edit on, or off (asking first about work that is not saved). */
  toggle: () => void;
}

const failure = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/**
 * The page's side of Edit mode (design §12.13). Turning it on reads the round
 * again if it is out of date, so the head the reader edits is what is on disk,
 * and the first file found to differ from its round after that reads it once
 * more. Turning it off asks before unsaved work is lost (counting what the
 * columns are still holding back, which it asks them for first), and reads the
 * round again if anything was saved, so the diff and the comments catch up.
 */
export function useEditMode({ review, refresh, recheck }: UseEditModeInput): EditMode {
  const editing = useEditViewStore((state) => state.editing);
  const moved = useEditViewStore((state) => state.moved);
  const root = review?.root ?? null;
  const unsavedNow = useDirtyPaths(root);
  const guard = useUnsavedGuard();
  const blocked = review ? editBlockedReason(review) : 'The review is still opening';
  const stale = review?.staleness.stale === true;
  const [entering, setEntering] = useState(false);
  // Turning it on is under way, which a second press must not start again.
  const starting = useRef(false);
  // Moves when another review opens or the page closes: Edit is not turned on for one it was not asked for.
  const session = useRef(0);
  const latest = useRef({ root, guard, blocked, stale, refresh, recheck });
  useLayoutEffect(() => {
    latest.current = { root, guard, blocked, stale, refresh, recheck };
  });

  const enter = useCallback(async () => {
    const { blocked: reason, stale: behind, refresh: read } = latest.current;
    if (starting.current) return;
    if (reason !== null) {
      toast.info("Edit isn't available here", { message: reason });
      return;
    }
    if (behind) {
      const asked = session.current;
      starting.current = true;
      setEntering(true);
      try {
        await read();
      } catch (error) {
        toast.error("Couldn't refresh the review", { message: failure(error) });
        return;
      } finally {
        starting.current = false;
        setEntering(false);
      }
      if (session.current !== asked) return;
    }
    useEditViewStore.getState().begin();
  }, []);

  const leave = useCallback(async () => {
    const { root: folder, guard: ask, refresh: read, recheck: look } = latest.current;
    // Typing is written to the buffer a beat after it pauses; what the columns still hold is asked for, and the buffers are read after.
    flushColumnEdits();
    const unsaved = folder === null ? [] : dirtyPaths(folder);
    if (unsaved.length > 0 && folder !== null && !(await ask(folder, unsaved))) return;
    const store = useEditViewStore.getState();
    const saved = store.saved.length > 0;
    store.end();
    const catchUp = () => read().catch((error: unknown) => toast.error("Couldn't refresh the review", { message: failure(error) }));
    if (saved) {
      await catchUp();
    } else if (unsaved.length > 0) {
      // The dialog may have saved them; the repository says whether anything is different now.
      const fresh = await look().catch(() => undefined);
      if (fresh?.staleness.stale) await catchUp();
    }
  }, []);

  const toggle = useCallback(() => void (useEditViewStore.getState().editing ? leave() : enter()), [enter, leave]);

  // The command palette is mounted above the page, so it reaches the toggle through the store.
  useEffect(() => {
    useEditViewStore.getState().setToggler(toggle);
    return () => useEditViewStore.getState().setToggler(null);
  }, [toggle]);

  // A review is opened in its own session: Edit never carries over from another.
  const reviewId = review?.id ?? null;
  useEffect(() => {
    session.current += 1;
    useEditViewStore.getState().end();
    return () => {
      session.current += 1;
      useEditViewStore.getState().end();
    };
  }, [reviewId]);

  // A comparison that stops being of the files on disk ends Edit; there is nothing left to save to.
  useEffect(() => {
    if (!editing || blocked === null || review === undefined) return;
    useEditViewStore.getState().end();
    toast.info('Edit mode ended', { message: blocked });
  }, [blocked, editing, review]);

  // The disk moved after the round was read: once per Edit, the round is read again, so the files compare with what is on disk.
  const checked = useRef(false);
  useEffect(() => {
    if (!editing) {
      checked.current = false;
      return;
    }
    if (moved.length === 0 || checked.current || entering) return;
    checked.current = true;
    latest.current.refresh().catch((error: unknown) => toast.error("Couldn't refresh the review", { message: failure(error) }));
  }, [editing, entering, moved]);

  return { editing, entering, blocked, dirty: unsavedNow.length > 0, toggle };
}
