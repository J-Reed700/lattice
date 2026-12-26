/**
 * Coalesce frequent UI updates to one animation frame (optionally throttled to
 * `minIntervalMs`), with a hidden-tab timeout fallback.
 */
export function createFrameBatcher(callback: () => void, fallbackMs = 100, minIntervalMs = 0) {
  let frame: number | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastFlushAt = 0;

  const clearPending = () => {
    if (frame !== null && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(frame);
    if (timer !== null) clearTimeout(timer);
    frame = null;
    timer = null;
  };

  const flush = () => {
    clearPending();
    lastFlushAt = Date.now();
    callback();
  };

  const scheduleFrame = () => {
    if (frame === null && typeof requestAnimationFrame === 'function') {
      frame = requestAnimationFrame(flush);
    }
    if (timer === null) timer = setTimeout(flush, fallbackMs);
  };

  const schedule = () => {
    if (frame !== null || timer !== null) return;
    if (minIntervalMs > 0 && lastFlushAt > 0) {
      const remaining = minIntervalMs - (Date.now() - lastFlushAt);
      if (remaining > 0) {
        timer = setTimeout(() => {
          timer = null;
          scheduleFrame();
        }, remaining);
        return;
      }
    }
    scheduleFrame();
  };

  const cancel = () => {
    clearPending();
  };

  return { schedule, flush, cancel };
}
