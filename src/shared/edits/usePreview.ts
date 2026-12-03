import { useCallback, useEffect, useRef, useState } from 'react';

import { newId } from '@/lib/api';

import { openContentEdit, previewContentEdit } from './api';

import type { ContentEditPreview, ContentEditRequest, ContentRef, EditOp, EditableContent } from './types';
import type { SessionState } from './useStoredDraft';

const PREVIEW_DELAY_MS = 400;

/**
 * Runs an initial preview when the editor opens and debounced previews as
 * edits accumulate, guarding against stale responses and surfacing conflicts.
 */
export function usePreview({
  content,
  session,
  ops,
  opsSignature,
  buildEditRequest,
  onConflict,
}: {
  content: ContentRef;
  session: SessionState | null;
  ops: EditOp[];
  opsSignature: string;
  buildEditRequest: (opened: EditableContent, ops: EditOp[], editId: string) => ContentEditRequest;
  onConflict: (latest: EditableContent) => void;
}) {
  const [preview, setPreview] = useState<ContentEditPreview | null>(null);
  const initialPreviewSentRef = useRef(false);
  const lastOpsSigRef = useRef<string>('[]');
  const previewSeqRef = useRef(0);

  const runPreview = useCallback(
    async (opened: EditableContent, nextOps: EditOp[], editId: string) => {
      const seq = previewSeqRef.current + 1;
      previewSeqRef.current = seq;
      try {
        const result = await previewContentEdit(buildEditRequest(opened, nextOps, editId));
        if (seq !== previewSeqRef.current) return;
        if (!result.current) {
          const latest = await openContentEdit(content);
          if (seq !== previewSeqRef.current) return;
          onConflict(latest);
          return;
        }
        setPreview(result);
      } catch {
        // Preview failures should not block editing or overwrite active form feedback.
      }
    },
    [buildEditRequest, content, onConflict],
  );

  useEffect(() => {
    if (!session || session.conflict) return;
    if (!initialPreviewSentRef.current) {
      initialPreviewSentRef.current = true;
      lastOpsSigRef.current = '[]';
      void runPreview(session.opened, [], session.editId ?? newId());
      if (opsSignature === '[]') return;
    }

    if (opsSignature === lastOpsSigRef.current) return;
    const timer = setTimeout(() => {
      lastOpsSigRef.current = opsSignature;
      void runPreview(session.opened, ops, session.editId ?? newId());
    }, PREVIEW_DELAY_MS);
    return () => clearTimeout(timer);
  }, [ops, opsSignature, runPreview, session]);

  return preview;
}
