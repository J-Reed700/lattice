/**
 * A memory's validity window is picked as calendar days and stored as instants.
 * The days are the reader's local days, so "until today" lasts through tonight.
 */

import { format } from 'date-fns';

const DAY_PATTERN = /^(\d{4})-(\d{2})-(\d{2})$/;

/** Local midnight of a `yyyy-MM-dd` day, which is what a calendar works with. */
export function dayToDate(day: string): Date | undefined {
  const match = DAY_PATTERN.exec(day);
  if (!match) return undefined;
  return new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
}

/** The `yyyy-MM-dd` day a date falls on locally, or '' without a readable one. */
export function dateToDay(date: Date | undefined): string {
  return date && !Number.isNaN(date.getTime()) ? format(date, 'yyyy-MM-dd') : '';
}

/** The local day of a stored instant, for showing it and filling a form with it. */
export function localDayOf(iso: string | null | undefined): string {
  return iso ? dateToDay(new Date(iso)) : '';
}

function instantOn(
  day: string,
  original: string | null | undefined,
  setTime: (date: Date) => void,
): string | null {
  // A day left as it was keeps its stored time, which a synced memory may have set.
  if (original && localDayOf(original) === day) return original;
  const date = dayToDate(day);
  if (!date) return null;
  setTime(date);
  return date.toISOString();
}

/** When a memory valid from `day` starts being used: as that day begins. */
export function validFromInstant(day: string, original?: string | null): string | null {
  return instantOn(day, original, (date) => date.setHours(0, 0, 0, 0));
}

/** When a memory valid until `day` stops being used: as that day ends. */
export function validUntilInstant(day: string, original?: string | null): string | null {
  return instantOn(day, original, (date) => date.setHours(23, 59, 59, 999));
}

/**
 * Converts a picked `(fromDay, untilDay)` pair into UTC instants. Preserves
 * unchanged stored timestamps, unless a same-day edit collides with a stored
 * boundary timestamp (e.g. a legacy midnight `validUntil` paired with a newly
 * picked `validFrom` on the same day), in which case it spans the full local day.
 */
export function validityRangeInstants(
  fromDay: string,
  untilDay: string,
  originalFrom?: string | null,
  originalUntil?: string | null,
): { validFrom: string | null; validUntil: string | null } {
  const validFrom = validFromInstant(fromDay, originalFrom);
  const validUntil = validUntilInstant(untilDay, originalUntil);
  if (
    validFrom &&
    validUntil &&
    fromDay === untilDay &&
    new Date(validFrom).getTime() >= new Date(validUntil).getTime()
  ) {
    return {
      validFrom: validFromInstant(fromDay),
      validUntil: validUntilInstant(untilDay),
    };
  }
  return { validFrom, validUntil };
}
