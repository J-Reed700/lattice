/**
 * Where a screen says how to hand over what its editor holds that the buffer has
 * not heard yet. An editor reports a beat after typing, so whatever asks "is
 * anything unsaved?" for the whole app (the window closing) calls `flushEditors`
 * first and reads the answer after. The screens enrol their own way of doing it,
 * so this feature knows nothing of them.
 */

const flushers = new Set<() => void>();

/** A screen with editors says how to flush them. Returns how to take it back. */
export function registerEditorFlush(flush: () => void): () => void {
  flushers.add(flush);
  return () => {
    flushers.delete(flush);
  };
}

/** Hands every enrolled screen's editors' latest text to their buffers, now. */
export function flushEditors(): void {
  for (const flush of [...flushers]) flush();
}
