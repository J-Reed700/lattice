import { useEffect, useMemo, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { fromDocumentMetadata, fromFilePath } from '@/features/reading/model/sourceAdapter';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';
import { whyExternalUrlDidNotOpen } from '@/utils/openExternalUrl';

// Query key prefixes invalidated after importing a web URL into the library
// (reading stays decoupled from other feature folders per eslint import zones).
const IMPORT_INVALIDATION_KEYS = [
  ['library-documents'],
  ['dashboard'],
  ['corpus', 'shape'],
  ['spaces', 'documents'],
  ['search'],
] as const;

/**
 * Importing a web source's URL into the library from the reader: the space it
 * lands in, defaulting to the open conversation's, and the import itself.
 */
export function useSourceUrlImport(importableUrl: string | null, activeConversationId: string | null) {
  const api = useApi();
  const queryClient = useQueryClient();
  const conversations = useConversationsStore((state) => state.conversations);
  const spaces = useConversationsStore((state) => state.spaces);
  const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const loadConversationLinkedDocuments = useConversationsStore(
    (state) => state.loadConversationLinkedDocuments
  );
  const [isImportingUrl, setIsImportingUrl] = useState(false);
  const activeConversation = useMemo(
    () => conversations.find((conversation) => conversation.id === activeConversationId) ?? null,
    [conversations, activeConversationId]
  );
  const defaultImportSpaceId = activeConversation?.spaceId ?? selectedSpaceId ?? null;
  const [targetImportSpaceId, setTargetImportSpaceId] = useState<string>('');
  const allowUnscopedImport = !activeConversationId;
  const spaceNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const space of spaces) {
      map.set(space.id, space.name);
    }
    return map;
  }, [spaces]);

  useEffect(() => {
    if (defaultImportSpaceId) {
      setTargetImportSpaceId(defaultImportSpaceId);
      return;
    }
    if (!allowUnscopedImport && spaces.length > 0) {
      setTargetImportSpaceId(spaces[0].id);
      return;
    }
    setTargetImportSpaceId('');
  }, [allowUnscopedImport, defaultImportSpaceId, spaces]);

  const handleImportSourceUrl = async () => {
    if (!importableUrl || isImportingUrl) {
      return;
    }

    const scopeId = targetImportSpaceId.trim() || undefined;
    const conversationId = activeConversationId ?? undefined;
    const scopedSpaceName =
      (scopeId && spaceNameById.get(scopeId)) ||
      (defaultImportSpaceId ? spaceNameById.get(defaultImportSpaceId) : undefined);

    setIsImportingUrl(true);
    try {
      const result = await api.ingestWebUrl(importableUrl, {
        spaceId: scopeId,
        conversationId,
      });
      if (!result.ok) {
        toast.error("Couldn't import URL", { message: result.error });
        return;
      }

      const imported = result.data;
      void Promise.all(
        IMPORT_INVALIDATION_KEYS.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
      );
      toast.success('Source imported', {
        message: `${imported.title} (${imported.wordCount.toLocaleString()} words)${scopedSpaceName ? ` · ${scopedSpaceName}` : ''}`,
        action: {
          label: 'Open',
          onClick: () => {
            void (async () => {
              const openResult = await api.openFileById(imported.documentId);
              if (!openResult.ok) {
                toast.error("Saved, but couldn't open", {
                  message: openResult.error,
                });
                return;
              }
              if (openResult.data?.action !== 'render_internal') {
                return;
              }
              if (useReaderStore.getState().mountedPanes > 0) {
                const docResult = await api.getDocument(imported.documentId);
                const source = docResult.ok
                  ? fromDocumentMetadata(docResult.data).source
                  : {
                      ...fromFilePath(
                        openResult.data.contentPath,
                        openResult.data.title ?? imported.title,
                      ).source,
                      documentId: imported.documentId,
                      vaultDocumentId: imported.documentId,
                    };
                useReaderStore.getState().open(
                  `imported:${imported.documentId}`,
                  [source],
                  0,
                  null,
                  { citing: false, conversationId: conversationId ?? null },
                );
                return;
              }
              const externalOpen = await api.openFile(openResult.data.contentPath);
              if (externalOpen.ok && externalOpen.data.action !== 'render_internal') return;
              // An article saved without its page is only readable in the app,
              // and no reader is open here: show the address it came from.
              const failure = externalOpen.ok
                ? await whyExternalUrlDidNotOpen(importableUrl)
                : externalOpen.error;
              if (failure !== null) {
                toast.error("Saved, but couldn't open", { message: failure });
              }
            })();
          },
        },
      });
      if (conversationId) {
        void loadConversationLinkedDocuments(conversationId);
      }
    } finally {
      setIsImportingUrl(false);
    }
  };

  return {
    spaces,
    targetImportSpaceId,
    setTargetImportSpaceId,
    allowUnscopedImport,
    isImportingUrl,
    handleImportSourceUrl,
  };
}
