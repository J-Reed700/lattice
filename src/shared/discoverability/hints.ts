import { useCallback, useSyncExternalStore } from 'react';

export const SEEN_HINTS_STORAGE_KEY = 'lattice.seenHints.v1';

export type DiscoverabilityHintId = 'chat.replyTangent' | 'explorer.codeTangent';

type Listener = () => void;

const listeners = new Set<Listener>();
/** Fallback used only when localStorage is unavailable or throws on write. */
const memorySeen = new Set<DiscoverabilityHintId>();

let cachedRaw: string | null = null;
let cachedParsed: ReadonlySet<string> = new Set();

function emit(): void {
  for (const listener of listeners) {
    listener();
  }
}

function handleStorageEvent(event: StorageEvent): void {
  if (event.key === null || event.key === SEEN_HINTS_STORAGE_KEY) {
    emit();
  }
}

function subscribe(listener: Listener): () => void {
  if (listeners.size === 0 && typeof window !== 'undefined') {
    window.addEventListener('storage', handleStorageEvent);
  }
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && typeof window !== 'undefined') {
      window.removeEventListener('storage', handleStorageEvent);
    }
  };
}

function readStoredSeen(): ReadonlySet<string> {
  try {
    if (typeof localStorage === 'undefined') return cachedParsed;
    const raw = localStorage.getItem(SEEN_HINTS_STORAGE_KEY);
    if (raw === null) {
      if (cachedRaw !== null) {
        cachedRaw = null;
        cachedParsed = new Set();
      }
      return cachedParsed;
    }
    if (raw === cachedRaw) return cachedParsed;

    const parsed: unknown = JSON.parse(raw);
    const next = new Set<string>();
    if (Array.isArray(parsed)) {
      for (const entry of parsed) {
        if (typeof entry === 'string') next.add(entry);
      }
    }
    cachedRaw = raw;
    cachedParsed = next;
    return next;
  } catch {
    return new Set();
  }
}

export function isHintSeen(id: DiscoverabilityHintId): boolean {
  return memorySeen.has(id) || readStoredSeen().has(id);
}

/**
 * Permanently marks a contextual hint as seen so it stays hidden across
 * sessions. Safe when localStorage is unavailable or throws.
 */
export function markHintSeen(id: DiscoverabilityHintId): void {
  const stored = readStoredSeen();
  if (stored.has(id) || memorySeen.has(id)) return;

  const next = new Set(stored);
  next.add(id);

  try {
    if (typeof localStorage !== 'undefined') {
      const serialized = JSON.stringify(Array.from(next));
      localStorage.setItem(SEEN_HINTS_STORAGE_KEY, serialized);
      cachedRaw = serialized;
      cachedParsed = next;
    } else {
      memorySeen.add(id);
    }
  } catch {
    memorySeen.add(id);
  }

  emit();
}

export function useDiscoverabilityHint(id: DiscoverabilityHintId): {
  visible: boolean;
  dismiss: () => void;
} {
  const visible = useSyncExternalStore(
    subscribe,
    () => !isHintSeen(id),
    () => false,
  );
  const dismiss = useCallback(() => {
    markHintSeen(id);
  }, [id]);

  return { visible, dismiss };
}

/** Clears both in-memory fallback and persisted state; intended for tests. */
export function resetHintsForTests(): void {
  memorySeen.clear();
  cachedRaw = null;
  cachedParsed = new Set();
  try {
    if (typeof localStorage !== 'undefined') {
      localStorage.removeItem(SEEN_HINTS_STORAGE_KEY);
    }
  } catch {
    // Storage unavailable in test environment.
  }
  emit();
}
