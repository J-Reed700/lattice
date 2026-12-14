/**
 * Pure URL helpers for jumping to Folder Explorer (`/explorer`) from any
 * surface without importing `@/features/explorer`.
 *
 * Matches the query parameters consumed by `ExplorerPage.tsx`:
 * `?root=<canonicalRoot>&path=<relativePath>&line=<1-based-line>`.
 */

const normalizeSlashes = (value: string): string => value.replace(/\\/g, '/');

/**
 * Build a route URL that opens `rootPath` in Folder Explorer, optionally
 * focusing a relative `path` and 1-based `line`.
 */
export function buildExplorerUrl(
  rootPath: string,
  path?: string | null,
  line?: number | null,
): string {
  const params = new URLSearchParams({ root: rootPath });
  const cleanedPath = path ? normalizeSlashes(path).replace(/^\/+/, '') : '';
  if (cleanedPath) {
    params.set('path', cleanedPath);
  }
  if (typeof line === 'number' && Number.isInteger(line) && line >= 1) {
    params.set('line', String(line));
  }
  return `/explorer?${params.toString()}`;
}

/**
 * If `filePath` sits strictly inside `rootPath`, return its `/`-separated
 * path relative to `rootPath`; otherwise `null`.
 */
export function relativePathUnderRoot(filePath: string, rootPath: string): string | null {
  const normalizedFile = normalizeSlashes(filePath).trim();
  const normalizedRoot = normalizeSlashes(rootPath).trim().replace(/\/+$/, '');
  if (!normalizedFile || !normalizedRoot) {
    return null;
  }

  const prefix = `${normalizedRoot}/`;
  if (normalizedFile.startsWith(prefix)) {
    const rest = normalizedFile.slice(prefix.length).replace(/^\/+/, '');
    return rest || null;
  }

  // Case-insensitive fallback for macOS / Windows paths while preserving original casing.
  if (normalizedFile.toLowerCase().startsWith(prefix.toLowerCase())) {
    const rest = normalizedFile.slice(prefix.length).replace(/^\/+/, '');
    return rest || null;
  }

  return null;
}
