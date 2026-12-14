import { describe, expect, it } from 'vitest';

import { buildExplorerUrl, normalizePathForCompare, relativePathUnderRoot } from '../navigation';

describe('buildExplorerUrl', () => {
  it('encodes root path only when path and line are omitted', () => {
    expect(buildExplorerUrl('/Users/ada/Projects/lattice')).toBe(
      '/explorer?root=%2FUsers%2Fada%2FProjects%2Flattice',
    );
  });

  it('encodes root and normalized relative path', () => {
    expect(buildExplorerUrl('/Users/ada/repo', '/src\\features\\corpus.ts')).toBe(
      '/explorer?root=%2FUsers%2Fada%2Frepo&path=src%2Ffeatures%2Fcorpus.ts',
    );
  });

  it('includes valid 1-based integer line numbers and ignores invalid lines', () => {
    expect(buildExplorerUrl('/repo', 'src/main.rs', 42)).toBe(
      '/explorer?root=%2Frepo&path=src%2Fmain.rs&line=42',
    );
    expect(buildExplorerUrl('/repo', 'src/main.rs', 0)).toBe(
      '/explorer?root=%2Frepo&path=src%2Fmain.rs',
    );
    expect(buildExplorerUrl('/repo', 'src/main.rs', -5)).toBe(
      '/explorer?root=%2Frepo&path=src%2Fmain.rs',
    );
    expect(buildExplorerUrl('/repo', 'src/main.rs', 3.5)).toBe(
      '/explorer?root=%2Frepo&path=src%2Fmain.rs',
    );
    expect(buildExplorerUrl('/repo', null, null)).toBe('/explorer?root=%2Frepo');
  });
});

describe('relativePathUnderRoot', () => {
  it('extracts a clean slash-separated relative path under a matching root', () => {
    expect(relativePathUnderRoot('/Users/ada/Notes/recipes/rye.md', '/Users/ada/Notes')).toBe(
      'recipes/rye.md',
    );
    expect(relativePathUnderRoot('/Users/ada/Notes/recipes/rye.md', '/Users/ada/Notes/')).toBe(
      'recipes/rye.md',
    );
    expect(relativePathUnderRoot('C:\\Docs\\paper.pdf', 'C:\\Docs')).toBe('paper.pdf');
  });

  it('rejects sibling paths that only share a string prefix', () => {
    expect(relativePathUnderRoot('/Users/ada/Notes2/rye.md', '/Users/ada/Notes')).toBeNull();
    expect(relativePathUnderRoot('/Users/ada/Notes', '/Users/ada/Notes')).toBeNull();
    expect(relativePathUnderRoot('https://example.com/a', '/Users/ada/Notes')).toBeNull();
  });

  it('preserves POSIX case sensitivity while matching Windows paths case-insensitively', () => {
    expect(relativePathUnderRoot('/tmp/Repo/file.ts', '/tmp/repo')).toBeNull();
    expect(relativePathUnderRoot('C:\\Repo\\Sub\\file.ts', 'c:/repo')).toBe('Sub/file.ts');
    expect(relativePathUnderRoot('\\\\?\\C:\\Repo\\file.ts', 'C:\\repo')).toBe('file.ts');
  });
});

describe('normalizePathForCompare', () => {
  it('preserves case sensitivity on POSIX paths', () => {
    expect(normalizePathForCompare('/tmp/Repo')).not.toBe(normalizePathForCompare('/tmp/repo'));
    expect(normalizePathForCompare('/tmp/Repo/')).toBe('/tmp/Repo');
  });

  it('normalizes case, separators, and verbatim/UNC prefixes on Windows paths', () => {
    expect(normalizePathForCompare('C:\\Repo')).toBe(normalizePathForCompare('c:/repo'));
    expect(normalizePathForCompare('\\\\?\\C:\\Repo')).toBe(normalizePathForCompare('C:\\repo'));
    expect(normalizePathForCompare('\\\\?\\UNC\\Server\\Share\\Repo')).toBe(
      normalizePathForCompare('//server/share/repo'),
    );
  });
});
