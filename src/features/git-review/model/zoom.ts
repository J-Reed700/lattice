/**
 * How close the reader is to the change (design §12.12): three levels of one
 * gesture. The **map** shows every file as a tile, the **strip** is the
 * columns side by side, and **focus** is one file at the strip's whole width,
 * with its unchanged lines open, read like a page. Pure: the page owns the
 * level, this decides which level a step reaches, when a pinch counts as one
 * step, and how large the code is drawn.
 */

export type ZoomLevel = 'map' | 'strip' | 'focus';

/** From the furthest view to the nearest. */
export const ZOOM_LEVELS: readonly ZoomLevel[] = ['map', 'strip', 'focus'];

export const DEFAULT_ZOOM: ZoomLevel = 'strip';

export const ZOOM_LABELS: Readonly<Record<ZoomLevel, string>> = { map: 'Map', strip: 'Strip', focus: 'Focus' };

export function isZoomLevel(value: unknown): value is ZoomLevel {
  return ZOOM_LEVELS.some((level) => level === value);
}

/** One level nearer (`1`) or further (`-1`); the ends stay where they are. */
export function stepZoom(level: ZoomLevel, direction: 1 | -1): ZoomLevel {
  const at = ZOOM_LEVELS.indexOf(level);
  return ZOOM_LEVELS[Math.min(Math.max(at + direction, 0), ZOOM_LEVELS.length - 1)] ?? level;
}

/** Focus reads a file whole: the runs of unchanged lines are open. */
export const opensUnchangedLines = (level: ZoomLevel): boolean => level === 'focus';

/** In focus a column is as wide as the strip it fills; before the strip is measured it keeps `fallback`. */
export const focusColumnPx = (stripPx: number, fallback: number): number => (stripPx > 0 ? stripPx : fallback);

// Pinch ---------------------------------------------------------------------------

/**
 * A trackpad pinch arrives as a stream of wheel events with `ctrlKey` set,
 * `deltaY` below zero while the fingers spread (closer in) and above while they
 * close. One pinch is one step, however long it runs: the events that follow a
 * step are swallowed until the stream has been quiet for a moment.
 */
export const PINCH_STEP_DELTA = 48;
export const PINCH_QUIET_MS = 220;

export interface PinchState {
  /** What the gesture has added up to since its last step. */
  sum: number;
  /** When the last event came. */
  last: number;
  /** A step was taken: events up to this time belong to the same gesture. */
  lockedUntil: number;
}

export const IDLE_PINCH: PinchState = { sum: 0, last: Number.NEGATIVE_INFINITY, lockedUntil: Number.NEGATIVE_INFINITY };

/** What `deltaY` of a wheel event is in pixels; a wheel that reports lines or pages is scaled up. */
export function wheelPixels(deltaY: number, deltaMode: number): number {
  if (deltaMode === 1) return deltaY * 16;
  if (deltaMode === 2) return deltaY * 400;
  return deltaY;
}

/** The pinch after one wheel event at time `now` (ms), and the step it completes, if any. */
export function readPinch(state: PinchState, pixels: number, now: number): { state: PinchState; step: 0 | 1 | -1 } {
  if (now < state.lockedUntil) {
    // Still the gesture that stepped: it holds the lock for as long as it runs.
    return { state: { sum: 0, last: now, lockedUntil: now + PINCH_QUIET_MS }, step: 0 };
  }
  // A new gesture starts from nothing, not from what the last one left over.
  const carried = now - state.last > PINCH_QUIET_MS ? 0 : state.sum;
  const sum = carried + pixels;
  if (Math.abs(sum) < PINCH_STEP_DELTA) return { state: { sum, last: now, lockedUntil: state.lockedUntil }, step: 0 };
  return { state: { sum: 0, last: now, lockedUntil: now + PINCH_QUIET_MS }, step: sum < 0 ? 1 : -1 };
}

// Code size -----------------------------------------------------------------------

export const CODE_PX_DEFAULT = 12.5;
export const CODE_PX_MIN = 10;
export const CODE_PX_MAX = 20;
export const CODE_PX_STEP = 0.5;

/** A size in half pixels, inside the range the diff stays readable and laid out in. */
export const clampCodePx = (px: number): number =>
  Math.round(Math.min(CODE_PX_MAX, Math.max(CODE_PX_MIN, px)) / CODE_PX_STEP) * CODE_PX_STEP;

/** The size one step larger (`1`) or smaller (`-1`). */
export const stepCodePx = (px: number, direction: 1 | -1): number => clampCodePx(px + direction * CODE_PX_STEP);

/** "12.5 px", "14 px". */
export const describeCodePx = (px: number): string => `${Number.isInteger(px) ? px : px.toFixed(1)} px`;
