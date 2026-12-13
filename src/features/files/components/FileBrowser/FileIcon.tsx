/**
 * File Icon Component
 *
 * Purpose: Display appropriate icon for file types
 */

import {
  File,
  FileText,
  FileCode,
  FileArchive,
  FileAudio,
  FileVideo,
  FileSpreadsheet,
  Image,
  Globe,
} from 'lucide-react';

import { cn } from '@/lib/utils';
import { type DocumentMetadata, getFileExtension } from '@/types/fileBrowser';

interface FileIconProps {
  file: DocumentMetadata;
  className?: string;
  size?: number;
}

/** The short label a reader recognises a format by. */
const FORMAT_LABELS: Record<string, string> = {
  pdf: 'PDF',
  md: 'MD',
  markdown: 'MD',
  txt: 'TXT',
  doc: 'DOC',
  docx: 'DOC',
  rtf: 'RTF',
  odt: 'ODT',
  epub: 'EPUB',
  html: 'HTML',
  htm: 'HTML',
  pptx: 'PPT',
  ppt: 'PPT',
  xlsx: 'XLS',
  xls: 'XLS',
  csv: 'CSV',
  json: 'JSON',
};

const BADGE_TONE =
  'bg-surface-sunken text-text-secondary ring-1 ring-inset ring-border-subtle';

/**
 * Calm warm-stone format badge tile (`MD`, `PDF`, `DOC`, `CSV`) with Lucide
 * glyph fallback for formats without a short label.
 */
export function FileIcon({ file, className = '', size = 16 }: FileIconProps) {
  const isWeb = file.web;
  const ext = (file.fileType || getFileExtension(file.fileName) || '').toLowerCase();
  const label = isWeb ? null : FORMAT_LABELS[ext];
  const tile = Math.round(size * 1.875);
  const Icon = getIconComponent(file);

  return (
    <span
      aria-hidden="true"
      style={{ width: tile, height: tile }}
      className={cn('inline-flex items-center justify-center rounded-lg', BADGE_TONE, className)}
    >
      {label ? (
        <span
          className="font-sans font-semibold leading-none tracking-[0.02em]"
          style={{ fontSize: label.length > 3 ? Math.max(7.5, size * 0.45) : Math.max(8.5, size * 0.54) }}
        >
          {label}
        </span>
      ) : (
        <Icon size={Math.round(size * 0.94)} />
      )}
    </span>
  );
}

function getIconComponent(file: DocumentMetadata): React.ComponentType<{ className?: string; size?: number }> {
  if (file.web) {
    return Globe;
  }

  const ext = file.fileType || getFileExtension(file.fileName);

  // Documents
  if (['pdf', 'doc', 'docx', 'txt', 'md', 'markdown'].includes(ext)) {
    return FileText;
  }

  // Images
  if (['jpg', 'jpeg', 'png', 'gif', 'svg', 'webp', 'ico', 'bmp'].includes(ext)) {
    return Image;
  }

  // Code
  if (['js', 'jsx', 'ts', 'tsx', 'py', 'rs', 'go', 'java', 'cpp', 'c', 'html', 'css', 'json', 'xml', 'yml', 'yaml'].includes(ext)) {
    return FileCode;
  }

  // Archives
  if (['zip', 'rar', 'tar', 'gz', '7z'].includes(ext)) {
    return FileArchive;
  }

  // Video
  if (['mp4', 'mov', 'avi', 'mkv', 'webm', 'flv'].includes(ext)) {
    return FileVideo;
  }

  // Audio
  if (['mp3', 'wav', 'ogg', 'flac', 'aac', 'm4a'].includes(ext)) {
    return FileAudio;
  }

  // Spreadsheets
  if (['xlsx', 'xls', 'csv'].includes(ext)) {
    return FileSpreadsheet;
  }

  // Default
  return File;
}
