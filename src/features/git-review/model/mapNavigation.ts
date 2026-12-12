/**
 * Moving up and down the map by what is on screen (design §12.12): a directory
 * heading is a full-width row of its own and a directory's last row is rarely
 * full, so the tile a column below is not a fixed number of tiles on. Pure.
 */

/** Where a tile is, as the browser lays it out. */
export interface TileRect {
  path: string;
  top: number;
  left: number;
}

/** Tiles whose tops are this close, in pixels, are in one row. */
const SAME_ROW_PX = 1;

/**
 * Whether the tiles are laid out, which the browser has not done for a grid that
 * is hidden or has no layout engine (every tile is then in one place), and which
 * a row of tiles that fits on one line has: its tiles are side by side.
 */
export const isLaidOut = (rects: ReadonlyArray<TileRect>): boolean =>
  rects.some((rect) => rect.top !== rects[0]?.top || rect.left !== rects[0]?.left);

/**
 * The tile one row `direction` of `from` (1 below, -1 above): in the nearest
 * row on that side, the tile whose left edge is closest to `from`'s, the one
 * further left when two are as close. `null` when `from` is not among the
 * tiles or no row lies on that side, which is also what a grid without a
 * layout (every tile at the origin) says.
 */
export function nextTileVertically(rects: ReadonlyArray<TileRect>, from: string, direction: 1 | -1): string | null {
  const origin = rects.find((rect) => rect.path === from);
  if (!origin) return null;
  const beyond = rects.filter((rect) => (rect.top - origin.top) * direction > SAME_ROW_PX);
  if (beyond.length === 0) return null;
  const nearestTop = direction === 1 ? Math.min(...beyond.map((rect) => rect.top)) : Math.max(...beyond.map((rect) => rect.top));
  let best: TileRect | null = null;
  let bestGap = Infinity;
  for (const rect of beyond) {
    if (Math.abs(rect.top - nearestTop) > SAME_ROW_PX) continue;
    const gap = Math.abs(rect.left - origin.left);
    if (gap < bestGap || (gap === bestGap && best !== null && rect.left < best.left)) {
      best = rect;
      bestGap = gap;
    }
  }
  return best?.path ?? null;
}
