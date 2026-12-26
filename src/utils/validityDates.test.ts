import { describe, expect, it } from 'vitest';

import {
  dateToDay,
  dayToDate,
  localDayOf,
  validFromInstant,
  validityRangeInstants,
  validUntilInstant,
} from './validityDates';

// Every expectation reads local `Date` parts, so these hold in any time zone.
const localParts = (iso: string | null) => {
  const date = new Date(iso as string);
  return [
    date.getFullYear(), date.getMonth() + 1, date.getDate(),
    date.getHours(), date.getMinutes(), date.getSeconds(), date.getMilliseconds(),
  ];
};

describe('validity dates', () => {
  it('starts a day at local midnight and ends it just before the next', () => {
    expect(localParts(validFromInstant('2026-12-21'))).toEqual([2026, 12, 21, 0, 0, 0, 0]);
    expect(localParts(validUntilInstant('2026-12-21'))).toEqual([2026, 12, 21, 23, 59, 59, 999]);
  });

  it('stores UTC instants', () => {
    expect(validFromInstant('2026-12-21')).toMatch(/Z$/);
    expect(validUntilInstant('2026-12-21')).toMatch(/Z$/);
  });

  it('keeps a same-day range in order', () => {
    const from = validFromInstant('2026-12-21') as string;
    const until = validUntilInstant('2026-12-21') as string;
    expect(new Date(until).getTime()).toBeGreaterThan(new Date(from).getTime());
  });

  it('shows a stored instant as its local day', () => {
    for (const iso of ['2026-12-21T00:00:00Z', '2026-12-21T12:00:00Z', '2026-12-21T23:59:59+05:00']) {
      const date = new Date(iso);
      expect(dayToDate(localDayOf(iso))).toEqual(
        new Date(date.getFullYear(), date.getMonth(), date.getDate()),
      );
    }
    expect(localDayOf(validFromInstant('2026-03-01'))).toBe('2026-03-01');
    expect(localDayOf(validUntilInstant('2026-03-01'))).toBe('2026-03-01');
  });

  it('keeps the stored instant of a day that was not changed', () => {
    const original = '2026-12-21T08:30:00Z';
    const day = localDayOf(original);
    expect(validFromInstant(day, original)).toBe(original);
    expect(validUntilInstant(day, original)).toBe(original);
  });

  it('replaces the stored instant of a day that was changed', () => {
    const original = '2026-12-21T08:30:00Z';
    expect(localParts(validFromInstant('2027-01-02', original))).toEqual([2027, 1, 2, 0, 0, 0, 0]);
    expect(localParts(validUntilInstant('2027-01-02', original))).toEqual([2027, 1, 2, 23, 59, 59, 999]);
  });

  it('has nothing to store or show without a day', () => {
    expect(validFromInstant('')).toBeNull();
    expect(validUntilInstant('', '2026-12-21T08:30:00Z')).toBeNull();
    expect(validFromInstant('not a day')).toBeNull();
    expect(dayToDate('')).toBeUndefined();
    expect(dateToDay(undefined)).toBe('');
    expect(dateToDay(new Date(Number.NaN))).toBe('');
    expect(localDayOf(null)).toBe('');
    expect(localDayOf('not a date')).toBe('');
  });

  it('normalizes a same-day edit when a preserved boundary instant would collide', () => {
    const midnight = validFromInstant('2026-10-20') as string;
    const range = validityRangeInstants('2026-10-20', '2026-10-20', null, midnight);
    expect(localParts(range.validFrom)).toEqual([2026, 10, 20, 0, 0, 0, 0]);
    expect(localParts(range.validUntil)).toEqual([2026, 10, 20, 23, 59, 59, 999]);
    expect(new Date(range.validUntil as string).getTime()).toBeGreaterThan(
      new Date(range.validFrom as string).getTime(),
    );
  });
});
