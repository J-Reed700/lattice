import { describe, expect, it } from 'vitest';

import { fileFixture } from '../../__tests__/fixtures';
import { describeFile, splitPath } from '../fileLabels';
import { reviewAtPath } from '../paths';

describe('describeFile', () => {
  it('names the file and how it changed', () => {
    expect(describeFile(fileFixture('src/a.rs'))).toBe('src/a.rs, modified');
  });

  it('adds what is viewed, discussed and asked about, in that order', () => {
    const file = fileFixture('src/a.rs', { status: 'added', viewed: 'yes', openDiscussions: 2 });
    expect(describeFile(file, 1)).toBe('src/a.rs, added, viewed, 2 open discussions, 1 tangent');
    expect(describeFile(fileFixture('a.rs', { viewed: 'changedSince' }), 3)).toBe('a.rs, modified, changed since viewed, 3 tangents');
  });

  it('says when the file has edits that are not saved, after the rest', () => {
    expect(describeFile(fileFixture('src/a.rs'), 0, true)).toBe('src/a.rs, modified, unsaved edits');
    expect(describeFile(fileFixture('src/a.rs', { openDiscussions: 1 }), 2, true)).toBe('src/a.rs, modified, 1 open discussion, 2 tangents, unsaved edits');
  });
});

describe('splitPath', () => {
  it('splits a path into its directory and its name', () => {
    expect(splitPath('src/a/b.rs')).toEqual({ directory: 'src/a', name: 'b.rs' });
    expect(splitPath('README.md')).toEqual({ directory: '', name: 'README.md' });
  });
});

describe('reviewAtPath', () => {
  it('opens a review at a file, and a line when there is one', () => {
    expect(reviewAtPath('r1', 'src/a b.rs', null)).toBe('/review?review=r1&path=src%2Fa+b.rs');
    expect(reviewAtPath('r1', 'src/a.rs', '12')).toBe('/review?review=r1&path=src%2Fa.rs&line=12');
  });
});
