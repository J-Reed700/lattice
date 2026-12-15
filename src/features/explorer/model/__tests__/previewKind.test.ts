import { describe, expect, it } from 'vitest';

import { binaryPreviewKind, fileExtension, imageMimeType, joinExplorerPath, textPreviewKind } from '../previewKind';

describe('previewKind', () => {
  it('extracts lowercase extensions and ignores dotfiles without a secondary extension', () => {
    expect(fileExtension('docs/README.MD')).toBe('md');
    expect(fileExtension('assets/hero.WebP')).toBe('webp');
    expect(fileExtension('.gitignore')).toBe('');
    expect(fileExtension('Makefile')).toBe('');
  });

  it('classifies markdown and svg as text-previewable files', () => {
    expect(textPreviewKind('notes/outline.md')).toBe('markdown');
    expect(textPreviewKind('notes/draft.markdown')).toBe('markdown');
    expect(textPreviewKind('docs/guide.mdx')).toBe('markdown');
    expect(textPreviewKind('diagrams/flow.svg')).toBe('svg');
    expect(textPreviewKind('src/app.ts')).toBeNull();
  });

  it('classifies raster images, pdf, and docx as binary-previewable files', () => {
    for (const ext of ['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp']) {
      expect(binaryPreviewKind(`media/photo.${ext}`)).toBe('image');
    }
    expect(binaryPreviewKind('papers/study.pdf')).toBe('pdf');
    expect(binaryPreviewKind('legal/contract.docx')).toBe('docx');
    expect(binaryPreviewKind('assets/data.bin')).toBeNull();
  });

  it('resolves image MIME types cleanly', () => {
    expect(imageMimeType('a.png')).toBe('image/png');
    expect(imageMimeType('a.jpg')).toBe('image/jpeg');
    expect(imageMimeType('a.jpeg')).toBe('image/jpeg');
    expect(imageMimeType('a.webp')).toBe('image/webp');
    expect(imageMimeType('a.unknown')).toBe('application/octet-stream');
  });

  it('joins POSIX and Windows Explorer roots with relative paths', () => {
    expect(joinExplorerPath('/Users/me/notes', 'docs/report.pdf')).toBe('/Users/me/notes/docs/report.pdf');
    expect(joinExplorerPath('/Users/me/notes/', '/docs/report.pdf')).toBe('/Users/me/notes/docs/report.pdf');
    expect(joinExplorerPath('C:\\Users\\me\\notes\\', 'docs/report.pdf')).toBe('C:\\Users\\me\\notes\\docs\\report.pdf');
  });
});
