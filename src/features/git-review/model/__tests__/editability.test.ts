import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { reviewFixture } from '../../__tests__/fixtures';
import { columnEditBlock, editBlockedReason } from '../editability';

const round = (headKind: Wire.HeadKindDto, root: string | null = '/code/lattice') => {
  const review = reviewFixture({ root });
  return { root, snapshot: { ...review.snapshot, headKind } };
};

describe('where a review can be edited', () => {
  it('in a review whose head is the files on disk', () => {
    expect(editBlockedReason(round('worktree'))).toBeNull();
  });

  it('not in a review of commits, which are history', () => {
    expect(editBlockedReason(round('commit'))).toBe('This review compares commits, which are history');
  });

  it('not in a review of staged changes, which are read from the index', () => {
    expect(editBlockedReason(round('index'))).toBe('Staged changes are read from the index');
  });

  it('not in a review that has no folder on this computer to save to', () => {
    expect(editBlockedReason(round('worktree', null))).toBe("This review isn't of a folder on this computer");
  });
});

describe('which files of a round can be edited', () => {
  const side = (over: Partial<Wire.FileSideDto> = {}): Wire.FileSideDto => ({
    text: 'a\n',
    binary: false,
    tooLarge: false,
    lossy: false,
    lfs: false,
    lineEnding: 'lf',
    lineCount: 1,
    size: 2,
    ...over,
  });
  const file = (over: Partial<Pick<Wire.FileChangeDto, 'status' | 'binary'>> = {}) => ({ status: 'modified' as const, binary: false, ...over });

  it('takes a text file that was read whole, a new file too', () => {
    expect(columnEditBlock(file(), side(), side())).toBeNull();
    expect(columnEditBlock(file({ status: 'added' }), null, side())).toBeNull();
  });

  it.each<[string, Parameters<typeof columnEditBlock>, string]>([
    ['a deleted file', [file({ status: 'deleted' }), side(), null], 'The file is deleted in this review'],
    ['a submodule', [file({ status: 'submodule' }), null, null], 'A submodule is not a file'],
    ['a file with no new version', [file(), side(), null], 'This file has no new version to edit'],
    ['a binary file', [file({ binary: true }), side(), side()], 'Binary files are not edited here'],
    ['a binary new version', [file(), side(), side({ binary: true })], 'Binary files are not edited here'],
    ['a file too large to read', [file(), side(), side({ tooLarge: true })], 'This file is too large to edit'],
    ['a file stored with Git LFS', [file(), side(), side({ lfs: true })], 'This file is stored with Git LFS; the file on disk is its pointer'],
    ['a file that is not valid UTF-8', [file(), side(), side({ lossy: true })], "This file isn't valid UTF-8, and saving it would change its bytes"],
  ])('refuses %s, in words', (_name, args, reason) => {
    expect(columnEditBlock(...args)).toBe(reason);
  });
});
