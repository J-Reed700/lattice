import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';

import { isConflict } from '@/lib/api';
import { getErrorMessage } from '@/lib/errorUtils';

/** How long typing must pause before a change is saved. */
export const AUTOSAVE_DELAY_MS = 650;

export type AutosaveState = 'idle' | 'saving' | 'saved' | 'conflict' | 'error';

/** What the save indicator says: saving, a change still waiting or a failed save, or saved. */
export const saveStatusOf = (state: AutosaveState, dirty: boolean): 'saving' | 'unsaved' | 'saved' =>
  state === 'saving' ? 'saving' : dirty || state === 'error' || state === 'conflict' ? 'unsaved' : 'saved';

export interface UseAutosaveOptions<T> {
  value: T;
  /** The revision the next save is made against; each save moves on to the one it returns. */
  revision: number;
  save: (value: T, expectedRevision: number) => Promise<{ revision: number }>;
  delayMs?: number;
  /** While false nothing is saved. Turning it on takes the current value as already saved. */
  enabled?: boolean;
  /**
   * Logical scope identifier (for example, a practice session ID).
   * Switching scopes flushes any pending debounced edit for the previous scope
   * and isolates in-flight completions so they never overwrite the new scope.
   */
  scopeKey?: string | null;
}

interface ScopeState<T> {
  generation: number;
  revision: number;
  saved: T;
}

interface PendingSnapshot<T> {
  scopeKey: string | null | undefined;
  value: T;
  save: (value: T, expectedRevision: number) => Promise<{ revision: number }>;
}

export interface UseAutosaveResult {
  state: AutosaveState;
  error: string | null;
  /** Saves now if the value differs from the last saved one, and resolves once the attempt ends. `atRevision` replaces the revision to save against. */
  flush: (atRevision?: number) => Promise<void>;
}

/**
 * Saves `value` after a pause in changes, one save at a time, against a revision.
 * A failed save is not repeated until the value changes, `flush` is called, or, after
 * a conflict, a newer revision arrives.
 */
export function useAutosave<T>({
  value,
  revision,
  save,
  delayMs = AUTOSAVE_DELAY_MS,
  enabled = true,
  scopeKey,
}: UseAutosaveOptions<T>): UseAutosaveResult {
  const [state, setState] = useState<AutosaveState>('idle');
  const [error, setError] = useState<string | null>(null);

  const latest = useRef({ value, revision, save, enabled });
  latest.current = { value, revision, save, enabled };
  const scopeRef = useRef<ScopeState<T>>({ generation: 0, revision, saved: value });
  const prevScopeKeyRef = useRef<string | null | undefined>(scopeKey);
  const pendingEditRef = useRef<PendingSnapshot<T> | null>(null);
  const stateRef = useRef<AutosaveState>('idle');
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const chainRef = useRef<Promise<void>>(Promise.resolve());
  const mountedRef = useRef(true);

  const report = useCallback((next: AutosaveState, message: string | null) => {
    stateRef.current = next;
    if (!mountedRef.current) return;
    setState(next);
    setError(message);
  }, []);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) clearTimeout(timerRef.current);
    timerRef.current = null;
  }, []);

  const saveDetached = useCallback(async (targetScope: ScopeState<T>, snapshot: PendingSnapshot<T>): Promise<void> => {
    if (Object.is(snapshot.value, targetScope.saved)) return;
    try {
      const saved = await snapshot.save(snapshot.value, targetScope.revision);
      targetScope.saved = snapshot.value;
      targetScope.revision = saved.revision;
    } catch {
      // The user already left this scope; do not pollute the new scope's error state.
    }
  }, []);

  const saveIfChanged = useCallback(async (targetScope: ScopeState<T>): Promise<void> => {
    for (;;) {
      if (targetScope.generation !== scopeRef.current.generation || !latest.current.enabled) return;
      const current = latest.current.value;
      if (Object.is(current, targetScope.saved)) return;
      pendingEditRef.current = null;
      report('saving', null);
      const madeAt = targetScope.revision;
      const saveFn = latest.current.save;
      try {
        const saved = await saveFn(current, madeAt);
        targetScope.saved = current;
        targetScope.revision = saved.revision;
        if (targetScope.generation === scopeRef.current.generation) {
          report('saved', null);
        }
        return;
      } catch (cause) {
        if (targetScope.generation !== scopeRef.current.generation) return;
        const conflict = isConflict(cause);
        if (conflict && targetScope.revision !== madeAt) continue;
        report(conflict ? 'conflict' : 'error', getErrorMessage(cause, 'Your work could not be saved.'));
        return;
      }
    }
  }, [report]);

  const flush = useCallback((atRevision?: number) => {
    clearTimer();
    const targetScope = scopeRef.current;
    if (atRevision !== undefined) targetScope.revision = atRevision;
    pendingEditRef.current = null;
    chainRef.current = chainRef.current.then(() => saveIfChanged(targetScope));
    return chainRef.current;
  }, [clearTimer, saveIfChanged]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearTimer();
      const pending = pendingEditRef.current;
      pendingEditRef.current = null;
      const currentScope = scopeRef.current;
      if (pending) {
        if (
          pending.scopeKey === prevScopeKeyRef.current &&
          !Object.is(pending.value, currentScope.saved)
        ) {
          chainRef.current = chainRef.current.then(() => saveDetached(currentScope, pending));
        }
      }
    };
  }, [clearTimer, saveDetached]);

  useEffect(() => {
    if (prevScopeKeyRef.current === scopeKey) return;
    const prevKey = prevScopeKeyRef.current;
    const prevScope = scopeRef.current;
    const pending = pendingEditRef.current;
    pendingEditRef.current = null;
    prevScopeKeyRef.current = scopeKey;
    clearTimer();
    scopeRef.current = {
      generation: prevScope.generation + 1,
      revision: latest.current.revision,
      saved: latest.current.value,
    };
    if (pending && pending.scopeKey === prevKey && !Object.is(pending.value, prevScope.saved)) {
      chainRef.current = chainRef.current.then(() => saveDetached(prevScope, pending));
    }
    report('idle', null);
  }, [scopeKey, clearTimer, report, saveDetached]);

  useEffect(() => {
    if (!enabled) return;
    scopeRef.current.saved = latest.current.value;
    pendingEditRef.current = null;
    report('idle', null);
  }, [enabled, report]);

  const saveOverConflict = useEffectEvent(() => {
    if (enabled && stateRef.current === 'conflict') void flush();
  });
  useEffect(() => {
    scopeRef.current.revision = revision;
    saveOverConflict();
  }, [revision]);

  useEffect(() => {
    if (!enabled || Object.is(value, scopeRef.current.saved)) {
      if (enabled) pendingEditRef.current = null;
      return;
    }
    pendingEditRef.current = { scopeKey, value, save: latest.current.save };
    clearTimer();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void flush();
    }, delayMs);
    return clearTimer;
  }, [value, enabled, delayMs, scopeKey, clearTimer, flush]);

  return { state, error, flush };
}
