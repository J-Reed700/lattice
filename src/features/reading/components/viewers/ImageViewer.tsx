import { type FC, useEffect, useState } from 'react';

import DOMPurify from 'dompurify';

import { useApi } from '@/contexts/ApiContext';
import { readSourceBytes } from '@/features/reading/hooks/readSourceFile';
import type { CorpusSourceRef } from '@/types/corpus';
import { assetUrl } from '@/utils/assetUrl';

interface ImageViewerProps {
  filePath: string;
  corpusRef?: CorpusSourceRef;
  mimeType?: string;
}

const SVG_SANITIZE_CONFIG = {
  USE_PROFILES: { svg: true, svgFilters: true },
  ADD_TAGS: ['use'], // Allow safe SVG tags
  FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'foreignObject'],
  FORBID_ATTR: ['onerror', 'onload', 'onclick', 'onmouseover'],
};

function sanitizeSvgToObjectUrl(svgText: string): string {
  const clean = DOMPurify.sanitize(svgText, SVG_SANITIZE_CONFIG);
  const blob = new Blob([clean], { type: 'image/svg+xml' });
  return URL.createObjectURL(blob);
}

export const ImageViewer: FC<ImageViewerProps> = ({ filePath, corpusRef, mimeType }) => {
  const api = useApi();
  const [safeSrc, setSafeSrc] = useState<string>('');
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const isSVG = filePath.toLowerCase().endsWith('.svg') || mimeType === 'image/svg+xml';
  const corpusSourceId = corpusRef?.sourceId;
  const corpusEntryPath = corpusRef?.entryPath;

  useEffect(() => {
    const abortController = new AbortController();
    let active = true;
    let ownedObjectUrl: string | null = null;

    setError(null);

    if (corpusSourceId && corpusEntryPath) {
      setIsLoading(true);
      setSafeSrc('');
      void readSourceBytes(filePath, api, { sourceId: corpusSourceId, entryPath: corpusEntryPath })
        .then((result) => {
          if (!active) return;
          if (!result.ok) {
            setError(result.error || 'Failed to load image');
            setIsLoading(false);
            return;
          }
          const bytes = result.data;
          const url = isSVG
            ? sanitizeSvgToObjectUrl(new TextDecoder().decode(bytes))
            : URL.createObjectURL(
                new Blob(
                  [bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer],
                  { type: mimeType || 'application/octet-stream' },
                ),
              );
          ownedObjectUrl = url;
          setSafeSrc(url);
          setIsLoading(false);
        })
        .catch((err) => {
          if (!active) return;
          console.error('[ImageViewer] Corpus image load failed:', err);
          setError('Failed to load image');
          setIsLoading(false);
        });
    } else if (!isSVG) {
      // Non-SVG images are safe to load directly
      const src = assetUrl(filePath);
      setSafeSrc(src);
      setIsLoading(false);
    } else {
      // SVG requires sanitization
      setIsLoading(true);
      setSafeSrc('');
      fetch(assetUrl(filePath), { signal: abortController.signal })
        .then((response) => response.text())
        .then((svgText) => sanitizeSvgToObjectUrl(svgText))
        .then((url) => {
          if (!active) {
            URL.revokeObjectURL(url);
            return;
          }

          ownedObjectUrl = url;
          setSafeSrc(url);
          setIsLoading(false);
        })
        .catch((err) => {
          if (!active) return;

          console.error('[ImageViewer] SVG sanitization failed:', err);
          setError('Failed to load SVG');
          setIsLoading(false);
        });
    }

    return () => {
      active = false;
      abortController.abort();
      if (ownedObjectUrl) URL.revokeObjectURL(ownedObjectUrl);
    };
  }, [api, corpusEntryPath, corpusSourceId, filePath, isSVG, mimeType]);

  if (isLoading) {
    return (
      <div className="flex items-center justify-center p-8">
        <div className="h-8 w-8 animate-spin rounded-full border-b-2 border-accent" />
        <span className="ml-2.5 text-sm text-text-secondary">Loading image...</span>
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex items-center justify-center p-8">
        <p className="text-[hsl(var(--danger-fg))]">{error}</p>
      </div>
    );
  }

  return (
    <div className="flex justify-center items-center p-4">
      <img
        src={safeSrc}
        alt="Preview"
        className="max-w-full max-h-[60vh] object-contain rounded-lg"
        onError={() => setError('Failed to load image')}
      />
    </div>
  );
};
