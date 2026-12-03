import { describe, expect, it } from 'vitest';

import type { SearchResult } from '@/types';

import {
  cleanSearchPath,
  describeSearchLocation,
  inferSearchResultSource,
  inferSearchResultType,
} from '../searchFacets';

function result(overrides: Partial<SearchResult> = {}): SearchResult {
  return {
    id: 'r1',
    documentId: 'd1',
    title: 'Document',
    content: '',
    score: 1,
    path: '/Users/test/Notes/Document.md',
    position: null,
    vectorScore: null,
    bm25Score: null,
    vectorRank: null,
    bm25Rank: null,
    metadata: {},
    ...overrides,
  };
}

describe('searchFacets', () => {
  it('aligns inferred type buckets with backend type_bucket', () => {
    expect(inferSearchResultType(result({ path: '/lib/report.docx', title: 'report.docx' }))).toBe('Word');
    expect(inferSearchResultType(result({ path: '/lib/page.html', title: 'page.html' }))).toBe('HTML');
    expect(inferSearchResultType(result({ path: '/lib/data.csv', title: 'data.csv' }))).toBe('Spreadsheet');
    expect(inferSearchResultType(result({ path: '/lib/grid.xlsx', title: 'grid.xlsx' }))).toBe('Spreadsheet');
    expect(inferSearchResultType(result({ path: '/lib/app.ts', title: 'app.ts' }))).toBe('Code');
    expect(inferSearchResultType(result({ path: '/lib/book.epub', title: 'book.epub' }))).toBe('EPUB');
    expect(inferSearchResultType(result({ path: '/lib/unknown', title: 'unknown' }))).toBe('Other');
    expect(inferSearchResultType(result({ path: 'https://example.org/post' }))).toBe('Web');
    expect(
      inferSearchResultType(result({ path: '/Users/test/.lattice/web-archive/example.org/a/index.md' })),
    ).toBe('Web');
    expect(
      inferSearchResultType(result({ path: '/lib/doc.txt', metadata: { typeBucket: 'Word' } })),
    ).toBe('Word');
  });

  it('cleans and describes internal storage and web archive paths consistently', () => {
    const imported = '/Users/test/.lattice/files/ab12cd34/report.pdf';
    const archive = '/Users/test/.lattice/web-archive/example.org/article/index.md';
    expect(cleanSearchPath(imported)).toBe('report.pdf');
    expect(cleanSearchPath(archive)).toBe('article/index.md');
    expect(describeSearchLocation(imported)).toBe('Imported');
    expect(describeSearchLocation(archive)).toBe('Web archive · example.org');
    expect(inferSearchResultSource(result({ path: imported }))).toBe('Imported');
    expect(inferSearchResultSource(result({ path: archive }))).toBe('Web archive · example.org');
  });
});
