import {
  formatLibraryDisplayPath,
  isInternalLatticePath,
  isWebArchivePath,
  normalizeSlashPath,
  stripInternalLatticePrefix,
} from '@/shared/sources/libraryPaths';
import type { SearchResult } from '@/types';

const CODE_EXTENSIONS = new Set([
  'json',
  'js',
  'jsx',
  'ts',
  'tsx',
  'py',
  'rs',
  'go',
  'java',
]);

export interface SearchFacetOption {
  value: string;
  count: number;
}

export interface SearchFacets {
  types: SearchFacetOption[];
  sources: SearchFacetOption[];
}

/**
 * Strip internal `.lattice/files/<id>/` and `.lattice/web-archive/<domain>/`
 * prefixes so UI never leaks raw vault implementation paths.
 */
export function cleanSearchPath(path: string | undefined): string | null {
  if (!path) return null;
  const trimmed = path.trim();
  if (!trimmed) return null;
  if (/^https?:\/\//i.test(trimmed)) {
    return trimmed;
  }
  const stripped = stripInternalLatticePrefix(trimmed);
  return stripped || trimmed;
}

/**
 * Human-readable location breadcrumb for a search result:
 * "Papers › Halvorsen", "Imported", "Web archive · example.org", or "example.org".
 */
export function describeSearchLocation(path: string | undefined): string | null {
  return formatLibraryDisplayPath(path);
}

function getExtension(value: string | undefined): string | null {
  if (!value) return null;
  const clean = value.split(/[?#]/)[0] ?? value;
  const match = /\.([a-z0-9]{1,8})$/i.exec(clean.trim());
  return match ? match[1].toLowerCase() : null;
}

/**
 * Mirrors backend `type_bucket(web, file_type)` in
 * `crates/lattice-desktop/src/features/stats/type_bucket.rs`.
 */
function typeBucketFromFileType(web: boolean, fileType: string): string {
  if (web) return 'Web';
  const normalized = fileType.trim().toLowerCase();
  switch (normalized) {
    case 'pdf':
      return 'PDF';
    case 'md':
    case 'markdown':
      return 'Markdown';
    case 'txt':
    case 'rtf':
      return 'Text';
    case 'doc':
    case 'docx':
      return 'Word';
    case 'xls':
    case 'xlsx':
    case 'csv':
      return 'Spreadsheet';
    case 'html':
    case 'htm':
      return 'HTML';
    case '':
      return 'Other';
    default:
      if (CODE_EXTENSIONS.has(normalized)) return 'Code';
      return normalized.toUpperCase();
  }
}

export function inferSearchResultType(result: SearchResult): string {
  const explicitBucket =
    typeof result.metadata.typeBucket === 'string' && result.metadata.typeBucket.trim()
      ? result.metadata.typeBucket.trim()
      : typeof result.metadata.type_bucket === 'string' && result.metadata.type_bucket.trim()
        ? result.metadata.type_bucket.trim()
        : null;
  if (explicitBucket) return explicitBucket;

  const path = result.path || (result.metadata.path as string | undefined) || '';
  const isWeb =
    /^https?:\/\//i.test(path) ||
    isWebArchivePath(path) ||
    result.metadata.web === true;
  if (isWeb) return 'Web';

  const metaTypeRaw =
    typeof result.metadata.file_type === 'string'
      ? result.metadata.file_type
      : typeof result.metadata.fileType === 'string'
        ? result.metadata.fileType
        : '';

  const ext =
    getExtension(path) ||
    getExtension(typeof result.metadata.filename === 'string' ? result.metadata.filename : undefined) ||
    getExtension(result.title);

  return typeBucketFromFileType(false, ext || metaTypeRaw);
}

export function inferSearchResultSource(result: SearchResult): string | null {
  const path = result.path || (result.metadata.path as string | undefined);
  if (!path) return null;
  if (/^https?:\/\//i.test(path)) {
    return formatLibraryDisplayPath(path) ?? 'Web';
  }
  if (isInternalLatticePath(path)) {
    return formatLibraryDisplayPath(path);
  }
  const segments = normalizeSlashPath(path.trim()).split('/').filter(Boolean);
  if (segments.length <= 1) return null;
  return segments[segments.length - 2] ?? null;
}

function toSortedOptions(counts: Map<string, number>): SearchFacetOption[] {
  return Array.from(counts.entries())
    .map(([value, count]) => ({ value, count }))
    .sort((a, b) => b.count - a.count || a.value.localeCompare(b.value));
}

export function extractSearchFacets(results: SearchResult[]): SearchFacets {
  const typeCounts = new Map<string, number>();
  const sourceCounts = new Map<string, number>();

  for (const result of results) {
    const type = inferSearchResultType(result);
    typeCounts.set(type, (typeCounts.get(type) ?? 0) + 1);

    const source = inferSearchResultSource(result);
    if (source) {
      sourceCounts.set(source, (sourceCounts.get(source) ?? 0) + 1);
    }
  }

  return {
    types: toSortedOptions(typeCounts),
    sources: toSortedOptions(sourceCounts),
  };
}

export function filterSearchResults(
  results: SearchResult[],
  activeType: string | null,
  activeSource: string | null,
): SearchResult[] {
  if (!activeType && !activeSource) return results;
  return results.filter((result) => {
    if (activeType && inferSearchResultType(result) !== activeType) {
      return false;
    }
    if (activeSource && inferSearchResultSource(result) !== activeSource) {
      return false;
    }
    return true;
  });
}
