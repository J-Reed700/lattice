import { describe, expect, it } from 'vitest';

import {
  classifyFileContent,
  defaultLensLabel,
  defaultViewModeFor,
  isGitSource,
  isMarkdownPath,
  isProsePath,
  isSingleDocumentReview,
  LENS_PRESETS,
  sourceKindLabel,
} from '../contentKind';

describe('prose and code path classification', () => {
  it('classifies prose, document, and markup paths as prose', () => {
    for (const path of [
      'README.md',
      'docs/chapter-1.markdown',
      'notes/outline.mdx',
      'draft.txt',
      'contracts/MSA.docx',
      'papers/preprint.pdf',
      'manuscript.tex',
      'guide.rst',
    ]) {
      expect(isProsePath(path), path).toBe(true);
      expect(classifyFileContent(path), path).toBe('prose');
    }
  });

  it('classifies source code, tabular data, and extensionless files as code', () => {
    for (const path of [
      'src/main.rs',
      'app/index.tsx',
      'script.py',
      'Makefile',
      '.gitignore',
      'config.json',
      'data/table.csv',
      'data/metrics.tsv',
    ]) {
      expect(isProsePath(path), path).toBe(false);
      expect(classifyFileContent(path), path).toBe('code');
    }
  });

  it('detects markdown paths case-insensitively', () => {
    expect(isMarkdownPath('NOTES/DRAFT.MD')).toBe(true);
    expect(isMarkdownPath('guide.markdown')).toBe(true);
    expect(isMarkdownPath('post.mdx')).toBe(true);
    expect(isMarkdownPath('draft.txt')).toBe(false);
  });
});

describe('source kind labels and predicates', () => {
  it('maps every source kind to its pill label', () => {
    expect(sourceKindLabel('document')).toBe('Document');
    expect(sourceKindLabel('document_comparison')).toBe('Redline');
    expect(sourceKindLabel('folder_baseline')).toBe('Folder');
    expect(sourceKindLabel('folder_comparison')).toBe('Folder Diff');
    expect(sourceKindLabel('git')).toBe('Git');
    expect(sourceKindLabel('change_request')).toBe('PR');
  });

  it('distinguishes git sources from document and folder sources', () => {
    expect(isGitSource('git')).toBe(true);
    expect(isGitSource('change_request')).toBe(true);
    expect(isGitSource('document')).toBe(false);
    expect(isGitSource('document_comparison')).toBe(false);
    expect(isGitSource('folder_baseline')).toBe(false);
    expect(isGitSource('folder_comparison')).toBe(false);
  });

  it('recognizes single-document reviews', () => {
    expect(isSingleDocumentReview({ mode: 'document', head: { kind: 'file', path: '/a.md' } })).toBe(true);
    expect(
      isSingleDocumentReview({
        mode: 'document_comparison',
        base: { kind: 'file', path: '/a.md' },
        head: { kind: 'file', path: '/b.md' },
      }),
    ).toBe(false);
    expect(isSingleDocumentReview({ mode: 'uncommitted', untracked: true })).toBe(false);
  });
});

describe('review lenses metadata and labels', () => {
  it('lists all six built-in lens presets with descriptions', () => {
    expect(LENS_PRESETS.map((preset) => preset.kind)).toEqual([
      'auto',
      'general',
      'editorial',
      'research',
      'contract',
      'code',
    ]);
    for (const preset of LENS_PRESETS) {
      expect(preset.description.length).toBeGreaterThan(10);
    }
  });

  it('prefers custom lens names when provided and falls back to the kind label', () => {
    expect(defaultLensLabel({ kind: 'auto', name: null, rubric: null })).toBe('Auto');
    expect(defaultLensLabel({ kind: 'editorial', name: null, rubric: null })).toBe('Editorial');
    expect(defaultLensLabel({ kind: 'custom', name: 'Board Memo Rubric', rubric: 'Check clarity.' })).toBe(
      'Board Memo Rubric',
    );
    expect(defaultLensLabel({ kind: 'custom', name: '   ', rubric: 'Check clarity.' })).toBe('Custom');
  });
});

describe('default view mode selection', () => {
  it('defaults single-document reviews to document mode', () => {
    expect(
      defaultViewModeFor({
        comparison: { mode: 'document', head: { kind: 'file', path: '/docs/essay.md' } },
        path: 'essay.md',
        storedDiffMode: 'unified',
      }),
    ).toBe('document');
  });

  it('defaults non-git prose comparisons to redline mode while preserving code diff modes', () => {
    expect(
      defaultViewModeFor({
        comparison: {
          mode: 'document_comparison',
          base: { kind: 'file', path: '/v1.md' },
          head: { kind: 'file', path: '/v2.md' },
        },
        path: 'v2.md',
        storedDiffMode: 'unified',
      }),
    ).toBe('redline');

    expect(
      defaultViewModeFor({
        comparison: { mode: 'uncommitted', untracked: true },
        path: 'README.md',
        storedDiffMode: 'unified',
      }),
    ).toBe('unified');

    expect(
      defaultViewModeFor({
        comparison: { mode: 'uncommitted', untracked: true },
        path: 'src/lib.rs',
        storedDiffMode: 'split',
      }),
    ).toBe('split');
  });
});
