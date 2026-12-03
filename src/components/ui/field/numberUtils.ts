/** Clamps `value` to optional `[min, max]` bounds and normalizes `-0` to `0`. */
export function clampNumber(value: number, min?: number, max?: number): number {
  let clamped = value;
  if (min !== undefined && clamped < min) clamped = min;
  if (max !== undefined && clamped > max) clamped = max;
  return Object.is(clamped, -0) ? 0 : clamped;
}
