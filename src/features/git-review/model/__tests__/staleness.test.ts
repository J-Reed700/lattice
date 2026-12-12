import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { reviewFixture } from '../../__tests__/fixtures';
import { describeRefreshOutcome, describeStaleness, isRefreshOutcome } from '../staleness';

const staleness = (over: Partial<Wire.StalenessDto> = {}): Wire.StalenessDto => ({
  stale: true,
  headMoved: false,
  filesChanged: false,
  newCommits: null,
  ...over,
});

describe('describeStaleness', () => {
  it('says nothing while the repository has not moved', () => {
    expect(describeStaleness(staleness({ stale: false }))).toBeNull();
  });

  it('says the head moved, and by how many commits when that is known', () => {
    expect(describeStaleness(staleness({ headMoved: true }))).toBe('Head moved');
    expect(describeStaleness(staleness({ headMoved: true, newCommits: 1 }))).toBe('Head moved · 1 new commit');
    expect(describeStaleness(staleness({ headMoved: true, newCommits: 2 }))).toBe('Head moved · 2 new commits');
  });

  it('says files changed when the head did not move, and falls back to the repository changing', () => {
    expect(describeStaleness(staleness({ filesChanged: true }))).toBe('Files changed');
    expect(describeStaleness(staleness({ headMoved: true, filesChanged: true }))).toBe('Head moved');
    expect(describeStaleness(staleness())).toBe('The repository has changed');
  });
});

describe('describeRefreshOutcome', () => {
  const outcome = (over: Partial<Wire.RefreshOutcomeDto> = {}): Wire.RefreshOutcomeDto => ({
    review: reviewFixture({ snapshot: { ...reviewFixture().snapshot, sequence: 3 } }),
    moved: 0,
    outdated: 0,
    fileGone: 0,
    ...over,
  });

  it('names the round, and says nothing more when no discussion was touched', () => {
    expect(describeRefreshOutcome(outcome())).toEqual({ title: 'Refreshed to round 3' });
  });

  it('counts the discussions that moved, went outdated and lost their file', () => {
    expect(describeRefreshOutcome(outcome({ moved: 2, outdated: 1, fileGone: 1 }))).toEqual({
      title: 'Refreshed to round 3',
      message: '2 discussions moved · 1 outdated · 1 discussion on a file no longer in the review',
    });
    expect(describeRefreshOutcome(outcome({ moved: 1 })).message).toBe('1 discussion moved');
    expect(describeRefreshOutcome(outcome({ fileGone: 2 })).message).toBe('2 discussions on files no longer in the review');
  });
});

describe('isRefreshOutcome', () => {
  it('knows a refresh’s answer from any other', () => {
    expect(isRefreshOutcome({ review: reviewFixture(), moved: 0, outdated: 0, fileGone: 0 })).toBe(true);
    expect(isRefreshOutcome(reviewFixture())).toBe(false);
    expect(isRefreshOutcome({ review: { id: 'r1' }, moved: 0, outdated: 0, fileGone: 0 })).toBe(false);
    expect(isRefreshOutcome({ review: reviewFixture(), moved: '0', outdated: 0, fileGone: 0 })).toBe(false);
    expect(isRefreshOutcome(null)).toBe(false);
    expect(isRefreshOutcome(undefined)).toBe(false);
    expect(isRefreshOutcome('moved')).toBe(false);
  });
});
