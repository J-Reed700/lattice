import { afterEach, describe, expect, it, vi } from 'vitest';

import type { GitReviewFocusDto, RevisionTargetDto } from '@/lib/bindings';

import { isReviewHostingRoot, reviewFocusFor, revealInReview, revealOnDiskInReview, setReviewThreadHost } from '../reviewThreadHost';

const focus: GitReviewFocusDto = {
  reviewId: 'r1',
  snapshotId: 's1',
  path: 'src/a.rs',
  side: 'head',
  selection: { start: 11, count: 2 },
  visiblePaths: ['src/a.rs'],
};
const target: RevisionTargetDto = { at: 'inSnapshot', snapshotId: 's1', side: 'head', path: 'src/a.rs' };

afterEach(() => setReviewThreadHost(null));

describe('the review thread host', () => {
  it('hands a turn from the review\'s thread the focus the page holds', () => {
    const focusFor = vi.fn(() => focus);
    setReviewThreadHost({ focusFor, reveal: vi.fn(), revealOnDisk: vi.fn() });
    expect(reviewFocusFor('r1')).toEqual(focus);
    expect(focusFor).toHaveBeenCalledWith('r1');
  });

  it('opens a version of a file, and a file on disk, where the page shows them', () => {
    const reveal = vi.fn();
    const revealOnDisk = vi.fn();
    setReviewThreadHost({ focusFor: () => null, reveal, revealOnDisk });
    revealInReview(target, { first: 11, last: 12 });
    revealOnDiskInReview('src/b.rs', null);
    expect(reveal).toHaveBeenCalledWith(target, { first: 11, last: 12 });
    expect(revealOnDisk).toHaveBeenCalledWith('src/b.rs', null);
  });

  it('has no focus to give and opens nothing while no review page is open', () => {
    expect(reviewFocusFor('r1')).toBeNull();
    expect(() => revealInReview(target, null)).not.toThrow();
    expect(() => revealOnDiskInReview('src/a.rs', null)).not.toThrow();
  });

  it('forgets the page that closed', () => {
    const reveal = vi.fn();
    setReviewThreadHost({ focusFor: () => focus, reveal, revealOnDisk: vi.fn() });
    setReviewThreadHost(null);
    expect(reviewFocusFor('r1')).toBeNull();
    revealInReview(target, null);
    expect(reveal).not.toHaveBeenCalled();
  });

  it('recognizes when the open review hosts a repository folder (ignoring trailing slashes)', () => {
    expect(isReviewHostingRoot('/work/repo')).toBe(false);
    setReviewThreadHost({ root: '/work/repo/', focusFor: () => null, reveal: vi.fn(), revealOnDisk: vi.fn() });
    expect(isReviewHostingRoot('/work/repo')).toBe(true);
    expect(isReviewHostingRoot('/work/repo/')).toBe(true);
    expect(isReviewHostingRoot('/work/other')).toBe(false);
    expect(isReviewHostingRoot(null)).toBe(false);

    setReviewThreadHost({ root: null, focusFor: () => null, reveal: vi.fn(), revealOnDisk: vi.fn() });
    expect(isReviewHostingRoot('/work/repo')).toBe(false);
    setReviewThreadHost({ root: '/work/repo', focusFor: () => null, reveal: vi.fn(), revealOnDisk: vi.fn() });
    expect(isReviewHostingRoot('/work/repo')).toBe(true);
  });
});
