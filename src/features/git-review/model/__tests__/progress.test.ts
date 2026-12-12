import { describe, expect, it } from 'vitest';

import { describeProgress, reviewProgress } from '../progress';

const files = (...viewed: Array<'yes' | 'no' | 'changedSince'>) => viewed.map((mark) => ({ viewed: mark }));

describe('reviewProgress', () => {
  it('counts the files viewed against the files shown', () => {
    expect(reviewProgress(files('yes', 'no', 'yes', 'no'))).toEqual({
      viewed: 2,
      total: 4,
      changedSince: 0,
      fraction: 0.5,
      complete: false,
    });
  });

  it('does not count a file changed since it was viewed, and says how many there are', () => {
    const progress = reviewProgress(files('yes', 'changedSince'));
    expect(progress.viewed).toBe(1);
    expect(progress.changedSince).toBe(1);
    expect(progress.complete).toBe(false);
  });

  it('is complete when every file is viewed, and never for no files', () => {
    expect(reviewProgress(files('yes', 'yes')).complete).toBe(true);
    expect(reviewProgress([])).toMatchObject({ total: 0, fraction: 0, complete: false });
  });
});

describe('describeProgress', () => {
  it('says how far the reader is, in words', () => {
    expect(describeProgress(reviewProgress(files('yes', 'no', 'no')))).toBe('1 of 3 viewed');
    expect(describeProgress(reviewProgress(files('yes', 'yes')))).toBe('All 2 files viewed');
    expect(describeProgress(reviewProgress(files('yes')))).toBe('All 1 file viewed');
    expect(describeProgress(reviewProgress([]))).toBe('No files');
  });
});
