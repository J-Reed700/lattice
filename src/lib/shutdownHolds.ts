/**
 * A hold keeps the app open on a native close or quit while a feature asks the person what to do first, and it is
 * asked only then. It is not a pending save: those are flushed by other features before their own work too (a
 * synthesis, leaving a lesson), and a question put to the person, or a window closed after it, has no place there.
 * A hold returns true when it is keeping the app open on purpose and has taken over asking.
 */
const holds = new Set<() => boolean>();

export function registerShutdownHold(hold: () => boolean): () => void {
  holds.add(hold);
  return () => { holds.delete(hold); };
}

/** Runs every hold, so each gets to start its question; true when any of them is keeping the app open. */
export function heldForShutdown(): boolean {
  return [...holds].map((hold) => {
    try {
      return hold();
    } catch {
      // A fault in one feature's question must not keep the app from closing, with nothing said.
      return false;
    }
  }).some(Boolean);
}
