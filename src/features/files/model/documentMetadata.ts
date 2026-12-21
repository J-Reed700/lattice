import {
  formatLibraryDisplayPath,
  INTERNAL_FILES_DIR_PATTERN,
  INTERNAL_WEB_ARCHIVE_DIR_PATTERN,
  isInternalLatticePath,
  normalizeSlashPath,
} from '@/shared/sources/libraryPaths';
import { type DocumentMetadata } from '@/types/fileBrowser';
import { formatRelativeTime } from '@/utils/dateUtils';

const normalizeToken = (value: string): string => value.trim().toLowerCase();

export { isInternalLatticePath };

/** Short, plain type word for the meta line — never a badge. */
export const typeLabel = (doc: DocumentMetadata): string => {
  if (doc.web) return 'Web';
  const fileType = normalizeToken(doc.fileType ?? '');
  if (!fileType) return 'File';
  if (fileType === 'md' || fileType === 'markdown') return 'Markdown';
  return fileType.toUpperCase();
};

/** Whether the file's name already says its type, as "notes.md" does and the title of a saved web page does not. */
export const nameShowsType = (doc: DocumentMetadata): boolean => {
  const extension = /\.([^.\s]+)$/.exec(doc.fileName)?.[1];
  return extension !== undefined && typeLabel({ ...doc, web: false, fileType: extension }) === typeLabel(doc);
};

/**
 * Turn raw internal `.lattice/files/<id>/...` or deep filesystem paths into a
 * concise human-readable relative/source label. Callers should keep the raw
 * path on a `title` tooltip for power users.
 */
export const formatDisplayPath = (filePath: string | undefined | null): string | null =>
  formatLibraryDisplayPath(filePath);

export const formatFolderDisplayName = (folderPath: string): string => {
  const normalized = normalizeSlashPath(folderPath).replace(/\/+$/, '');
  if (INTERNAL_FILES_DIR_PATTERN.test(normalized)) {
    return 'Imported files';
  }
  if (INTERNAL_WEB_ARCHIVE_DIR_PATTERN.test(normalized)) {
    return 'Web archive';
  }
  return pathBasename(folderPath);
};

/** "9,800 words · 1h ago · PDF" */
export const metaLine = (
  doc: DocumentMetadata,
  options: { includeType?: boolean } = {},
): string => {
  const { includeType = true } = options;
  return [
    doc.wordCount > 0 ? `${doc.wordCount.toLocaleString()} words` : null,
    formatRelativeTime(doc.modifiedAt),
    includeType ? typeLabel(doc) : null,
  ]
    .filter(Boolean)
    .join(' · ');
};

export const pathBasename = (value: string): string => {
  const segments = normalizeSlashPath(value).split('/').filter(Boolean);
  return segments[segments.length - 1] ?? value;
};
