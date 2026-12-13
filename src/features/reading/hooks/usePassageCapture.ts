import { useCallback, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { PASSAGE_REFERENCES_QUERY_KEY } from '@/features/reading/hooks/usePassageReferencesQuery';
import { resolveVaultDocumentId } from '@/features/reading/model/sourceAdapter';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { formatSourceLocation } from '@/shared/sources/passageLocator';
import { toast } from '@/stores/toastStore';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';

/** Matches Rust `references::commands::MAX_ID_CHARS`. */
const MAX_REFERENCE_CHUNK_ID_CHARS = 200;

interface PassageCaptureOptions {
  source: SourceWithMetadata;
  initialLocator: PassageLocator | null;
  /** The location a viewer resolved for the passage (e.g. a PDF page), if one has. */
  resolvedLabel: string | undefined;
  onClose: () => void;
}

/**
 * The reader's capture verbs for a passage — save it as a reference, quote it
 * into the journal, ask about it in a new chat — and the journal draft the
 * second one opens.
 */
export function usePassageCapture({
  source,
  initialLocator,
  resolvedLabel,
  onClose,
}: PassageCaptureOptions) {
  const api = useApi();
  const navigate = useAppNavigate();
  const queryClient = useQueryClient();
  const [captureDraft, setCaptureDraft] = useState<string | null>(null);

  const captureLocator = useCallback(
    (text: string) => text.trim(),
    []
  );

  const handleReference = useCallback(
    async (text: string) => {
      if (source.corpusRef) return;
      const trimmed = captureLocator(text);
      if (!trimmed) return;
      const rawChunkId = initialLocator?.chunkId ?? source.chunkId;
      const chunkId =
        rawChunkId && [...rawChunkId].length <= MAX_REFERENCE_CHUNK_ID_CHARS ? rawChunkId : null;
      const filePath = source.filePath.trim() || source.webSnapshot?.url?.trim() || source.documentId;
      const result = await api.createPassageReference({
        documentId: resolveVaultDocumentId(source) ?? source.documentId,
        chunkId,
        filePath,
        fileName: source.fileName,
        locator: resolvedLabel ?? formatSourceLocation(source) ?? null,
        text: trimmed,
        title: null,
        note: null,
      });
      if (!result.ok) {
        // Say what actually went wrong. "Not available yet" was true while the
        // slice was unbuilt and is a lie now that it ships.
        toast.error("Couldn't save this reference", { message: result.error });
        return;
      }
      await queryClient.invalidateQueries({ queryKey: PASSAGE_REFERENCES_QUERY_KEY });
      toast.success('Saved to references', {
        message: 'Lattice will use this in future answers.',
      });
    },
    [captureLocator, api, source, initialLocator?.chunkId, resolvedLabel, queryClient]
  );

  const handleAddToJournal = useCallback(
    async (text: string) => {
      const trimmed = captureLocator(text);
      if (!trimmed) return;
      const location = resolvedLabel ?? formatSourceLocation(source);
      const attribution = location
        ? `— ${source.fileName}, ${location}`
        : `— ${source.fileName}`;
      const quoted = trimmed
        .split('\n')
        .map((line) => `> ${line}`)
        .join('\n');
      setCaptureDraft(`${quoted}\n${attribution}`);
    },
    [source, captureLocator, resolvedLabel]
  );

  const handleAskAbout = useCallback(
    (text: string) => {
      if (source.corpusRef) return;
      const trimmed = captureLocator(text);
      if (!trimmed) return;
      onClose();
      const vaultDocumentId = resolveVaultDocumentId(source);
      const destination = vaultDocumentId
        ? `/chat?new=1&documentId=${encodeURIComponent(vaultDocumentId)}`
        : '/chat?new=1';
      navigate(destination, {
        state: { quote: trimmed },
      });
    },
    [source, captureLocator, navigate, onClose]
  );

  return { captureDraft, setCaptureDraft, handleReference, handleAddToJournal, handleAskAbout };
}
