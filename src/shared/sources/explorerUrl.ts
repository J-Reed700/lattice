/**
 * Pure URL helpers for jumping to Folder Explorer (`/explorer`) from any
 * surface without importing `@/features/explorer`.
 *
 * Matches the query parameters consumed by `ExplorerPage.tsx`:
 * `?root=<canonicalRoot>&path=<relativePath>&line=<1-based-line>`.
 */

const normalizeSlashes = (value: string): string => value.replace(/\\/g, '/');

const isWindowsPath = (slashedPath: string): boolean =>
  /^\/\/\?\//.test(slashedPath) ||
  /^[a-zA-Z]:(?:\/|$)/.test(slashedPath) ||
  /^\/\/[^/]/.test(slashedPath);

const stripWindowsVerbatimPrefix = (slashedPath: string): string => {
  if (slashedPath.startsWith('//?/UNC/') || slashedPath.startsWith('//?/unc/')) {
    return `//${slashedPath.slice('//?/UNC/'.length)}`;
  }
  if (slashedPath.startsWith('//?/')) {
    return slashedPath.slice('//?/'.length);
  }
  return slashedPath;
};

/**
 * Normalize a filesystem path for cross-platform equality/deduplication:
 * strips Windows `\\?\` verbatim prefixes, normalizes separators, drops
 * trailing slashes except root `/`, and folds case ONLY for Windows paths
 * (drive letters, `\\?\`, or UNC) while preserving POSIX case sensitivity.
 */
export function normalizePathForCompare(value: string): string {
  const slashed = normalizeSlashes(value).trim();
  if (!slashed) {
    return '';
  }
  const windows = isWindowsPath(slashed);
  const cleaned = stripWindowsVerbatimPrefix(slashed);
  if (!cleaned) {
    return '';
  }
  const withoutTrailing = cleaned === '/' ? '/' : cleaned.replace(/\/+$/, '');
  return windows || isWindowsPath(withoutTrailing)
    ? withoutTrailing.toLowerCase()
    : withoutTrailing;
}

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
  const rawFile = normalizeSlashes(filePath).trim();
  const rawRoot = normalizeSlashes(rootPath).trim();
  const windows = isWindowsPath(rawFile) || isWindowsPath(rawRoot);
  const normalizedFile = stripWindowsVerbatimPrefix(rawFile);
  const normalizedRoot = stripWindowsVerbatimPrefix(rawRoot).replace(/\/+$/, '');
  if (!normalizedFile || !normalizedRoot) {
    return null;
  }

  const prefix = `${normalizedRoot}/`;
  if (normalizedFile.startsWith(prefix)) {
    const rest = normalizedFile.slice(prefix.length).replace(/^\/+/, '');
    return rest || null;
  }

  // Case-insensitive match ONLY for Windows paths (drive letters, verbatim, UNC);
  // preserve POSIX case sensitivity.
  if (windows && normalizedFile.toLowerCase().startsWith(prefix.toLowerCase())) {
    const rest = normalizedFile.slice(prefix.length).replace(/^\/+/, '');
    return rest || null;
  }

  return null;
}
