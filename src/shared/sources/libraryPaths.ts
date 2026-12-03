export const INTERNAL_FILES_PREFIX_PATTERN = /(?:^|\/)\.lattice\/files\/[^/]+(?:\/(.+))?$/i;
export const INTERNAL_FILES_DIR_PATTERN = /(?:^|\/)\.lattice\/files(?:\/[^/]+)?$/i;
export const INTERNAL_FILES_ROOT_PATTERN = /(?:^|\/)\.lattice\/files\//i;
export const INTERNAL_CAS_FILE_PATTERN = /(?:^|\/)\.lattice\/files\/[a-f0-9]{64}\/[^/]+$/i;
export const INTERNAL_WEB_ARCHIVE_PATTERN = /(?:^|\/)\.lattice\/web-archive\/([^/]+)(?:\/(.+))?$/i;
export const INTERNAL_WEB_ARCHIVE_DIR_PATTERN = /(?:^|\/)\.lattice\/web-archive$/i;

export function normalizeSlashPath(value: string): string {
  return value.replace(/\\/g, '/');
}

export function displayHostname(url: string): string | null {
  try {
    return new URL(url).hostname.replace(/^www\./, '');
  } catch {
    return null;
  }
}

export function isInternalFilesPath(filePath: string | undefined | null): boolean {
  if (!filePath) return false;
  return INTERNAL_FILES_ROOT_PATTERN.test(normalizeSlashPath(filePath));
}

export function isContentAddressedImportPath(filePath: string | undefined | null): boolean {
  if (!filePath) return false;
  return INTERNAL_CAS_FILE_PATTERN.test(normalizeSlashPath(filePath));
}

export function isInternalLatticePath(filePath: string | undefined | null): boolean {
  if (!filePath) return false;
  const normalized = normalizeSlashPath(filePath);
  return (
    INTERNAL_FILES_PREFIX_PATTERN.test(normalized) ||
    INTERNAL_WEB_ARCHIVE_PATTERN.test(normalized)
  );
}

export function isWebArchivePath(filePath: string | undefined | null): boolean {
  if (!filePath) return false;
  return INTERNAL_WEB_ARCHIVE_PATTERN.test(normalizeSlashPath(filePath));
}

/**
 * Strips `.lattice/files/<id>/` or `.lattice/web-archive/<domain>/` prefixes so
 * UI never leaks raw vault storage paths.
 */
export function stripInternalLatticePrefix(filePath: string): string {
  const normalized = normalizeSlashPath(filePath.trim());
  const webArchiveMatch = INTERNAL_WEB_ARCHIVE_PATTERN.exec(normalized);
  if (webArchiveMatch) {
    return webArchiveMatch[2] || webArchiveMatch[1] || normalized;
  }
  const internalFilesMatch = INTERNAL_FILES_PREFIX_PATTERN.exec(normalized);
  if (internalFilesMatch) {
    return internalFilesMatch[1] || normalized;
  }
  return filePath.trim();
}

/**
 * Human-readable source/location label for a library or search path:
 * hostnames for URLs, "Web archive · domain" / "Imported · ..." for internal
 * storage paths, and trailing parent folders otherwise.
 */
export function formatLibraryDisplayPath(filePath: string | undefined | null): string | null {
  if (!filePath) return null;
  const trimmed = filePath.trim();
  if (!trimmed) return null;

  if (/^https?:\/\//i.test(trimmed)) {
    return displayHostname(trimmed) ?? trimmed;
  }

  const normalized = normalizeSlashPath(trimmed);

  const webArchiveMatch = INTERNAL_WEB_ARCHIVE_PATTERN.exec(normalized);
  if (webArchiveMatch) {
    const domain = webArchiveMatch[1]?.replace(/^www\./, '');
    return domain ? `Web archive · ${domain}` : 'Web archive';
  }

  const internalFilesMatch = INTERNAL_FILES_PREFIX_PATTERN.exec(normalized);
  if (internalFilesMatch) {
    const rest = internalFilesMatch[1]?.split('/').filter(Boolean) ?? [];
    if (rest.length > 1) {
      return `Imported · ${rest.slice(0, -1).join(' › ')}`;
    }
    return 'Imported';
  }

  const segments = normalized.split('/').filter(Boolean);
  if (segments.length <= 1) return null;
  return segments.slice(Math.max(0, segments.length - 3), -1).join(' › ');
}
