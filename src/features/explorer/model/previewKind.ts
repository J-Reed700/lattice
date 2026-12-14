export type ExplorerTextPreviewKind = 'markdown' | 'svg';
export type ExplorerBinaryPreviewKind = 'image' | 'pdf' | 'docx';
export type ExplorerPreviewKind = ExplorerTextPreviewKind | ExplorerBinaryPreviewKind;

const MARKDOWN_EXTENSIONS = new Set(['md', 'markdown', 'mdx']);
const RASTER_IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp']);

const IMAGE_MIME_BY_EXTENSION: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  bmp: 'image/bmp',
};

export function fileExtension(path: string): string {
  const name = path.split('/').pop() ?? path;
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
}

/** Whether an Explorer text file supports a rendered Preview / Source toggle. */
export function textPreviewKind(path: string): ExplorerTextPreviewKind | null {
  const ext = fileExtension(path);
  if (MARKDOWN_EXTENSIONS.has(ext)) return 'markdown';
  if (ext === 'svg') return 'svg';
  return null;
}

/** Whether a binary Explorer file can be rendered with a rich document or image preview. */
export function binaryPreviewKind(path: string): ExplorerBinaryPreviewKind | null {
  const ext = fileExtension(path);
  if (RASTER_IMAGE_EXTENSIONS.has(ext)) return 'image';
  if (ext === 'pdf') return 'pdf';
  if (ext === 'docx') return 'docx';
  return null;
}

export function imageMimeType(path: string): string {
  return IMAGE_MIME_BY_EXTENSION[fileExtension(path)] ?? 'application/octet-stream';
}

/** Joins an Explorer folder root and a relative path into an absolute path on disk. */
export function joinExplorerPath(root: string, relativePath: string): string {
  const sep = root.includes('\\') && !root.includes('/') ? '\\' : '/';
  const trimmedRoot = root.replace(/[\\/]+$/, '');
  const trimmedRelative = relativePath.replace(/^[\\/]+/, '').split('/').join(sep);
  return `${trimmedRoot}${sep}${trimmedRelative}`;
}
