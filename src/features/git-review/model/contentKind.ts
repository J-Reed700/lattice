import {
  sourceKindFromComparison,
  type DomainComparisonSpecDto,
  type ReviewLensDto,
  type ReviewLensKindDto,
  type ReviewSourceKindDto,
} from '../api/reviewTypes';

import type { ColumnViewMode, DiffMode } from '../stores/reviewViewStore';

export type FileContentKind = 'prose' | 'code';

/**
 * File extensions treated as prose/document text rather than source code.
 * Mirrors `crates/lattice-core/src/domain/git_review/lens.rs::is_prose_path`.
 */
const PROSE_EXTENSIONS: ReadonlySet<string> = new Set([
  'md',
  'markdown',
  'mdx',
  'txt',
  'docx',
  'doc',
  'pdf',
  'odt',
  'rtf',
  'tex',
  'rst',
  'org',
  'adoc',
  'html',
  'htm',
  'csv',
  'tsv',
]);

const MARKDOWN_EXTENSIONS: ReadonlySet<string> = new Set(['md', 'markdown', 'mdx']);

function extensionOf(path: string): string | null {
  const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  const fileName = slash >= 0 ? path.slice(slash + 1) : path;
  const dot = fileName.lastIndexOf('.');
  if (dot <= 0 || dot === fileName.length - 1) return null;
  return fileName.slice(dot + 1).toLowerCase();
}

/** Whether `path` refers to a prose, document, markup, or tabular text file. */
export function isProsePath(path: string): boolean {
  const ext = extensionOf(path);
  return ext !== null && PROSE_EXTENSIONS.has(ext);
}

/** Whether `path` refers to a Markdown file that supports a rendered preview toggle. */
export function isMarkdownPath(path: string): boolean {
  const ext = extensionOf(path);
  return ext !== null && MARKDOWN_EXTENSIONS.has(ext);
}

/** Classify a file path as prose or code for default rendering and framing. */
export function classifyFileContent(path: string): FileContentKind {
  return isProsePath(path) ? 'prose' : 'code';
}

/** Short pill label for each review source family. */
export function sourceKindLabel(sourceKind: ReviewSourceKindDto): string {
  switch (sourceKind) {
    case 'document':
      return 'Document';
    case 'document_comparison':
      return 'Redline';
    case 'folder_baseline':
      return 'Folder';
    case 'folder_comparison':
      return 'Folder Diff';
    case 'git':
      return 'Git';
    case 'change_request':
      return 'PR';
  }
}

/** Whether the source family is backed by a Git repository or change request. */
export function isGitSource(sourceKind: ReviewSourceKindDto): boolean {
  return sourceKind === 'git' || sourceKind === 'change_request';
}

/** Whether the comparison is a single-document reading & annotation review (no base version). */
export function isSingleDocumentReview(comparison: DomainComparisonSpecDto): boolean {
  return comparison.mode === 'document';
}

export interface LensPreset {
  kind: Exclude<ReviewLensKindDto, 'custom'>;
  label: string;
  description: string;
}

/** Built-in review lenses with concise descriptions for pickers and dialogs. */
export const LENS_PRESETS: readonly LensPreset[] = [
  {
    kind: 'auto',
    label: 'Auto',
    description: 'Adapts automatically to documents, prose, or code.',
  },
  {
    kind: 'general',
    label: 'General',
    description: 'Checks substance, clarity, logic, completeness, and consistency.',
  },
  {
    kind: 'editorial',
    label: 'Editorial',
    description: 'Focuses on prose clarity, structure, argument strength, pacing, and tone.',
  },
  {
    kind: 'research',
    label: 'Research',
    description: 'Evaluates claims vs. evidence, methodology, assumptions, and citations.',
  },
  {
    kind: 'contract',
    label: 'Contract',
    description: 'Flags obligations, ambiguity, risk exposure, defined terms, and missing clauses.',
  },
  {
    kind: 'code',
    label: 'Code',
    description: 'Reviews correctness, edge cases, architecture, security, and maintainability.',
  },
];

const LENS_LABELS: Record<ReviewLensKindDto, string> = {
  auto: 'Auto',
  general: 'General',
  code: 'Code',
  editorial: 'Editorial',
  research: 'Research',
  contract: 'Contract',
  custom: 'Custom',
};

/** Display label for a review lens: its custom name when set, otherwise the kind's label. */
export function defaultLensLabel(lens: ReviewLensDto): string {
  const named = lens.name?.trim();
  if (named) return named;
  return LENS_LABELS[lens.kind] ?? 'Auto';
}

/**
 * Pick the smart default view mode for a file in a review when the reader has
 * not overridden the mode for this review yet:
 * - Single-document reviews open in calm `'document'` mode.
 * - Prose files in non-git comparisons open in word-level `'redline'` mode.
 * - Code and Git reviews keep the user's preferred `'unified'` / `'split'` (or `'redline'`) mode.
 */
export function defaultViewModeFor(options: {
  comparison: DomainComparisonSpecDto;
  path: string;
  storedDiffMode: DiffMode;
}): ColumnViewMode {
  const { comparison, path, storedDiffMode } = options;
  if (isSingleDocumentReview(comparison)) return 'document';
  if (storedDiffMode === 'redline') return 'redline';
  if (!isGitSource(sourceKindFromComparison(comparison)) && isProsePath(path)) return 'redline';
  return storedDiffMode;
}
