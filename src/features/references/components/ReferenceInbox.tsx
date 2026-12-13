import { useCallback, useEffect, useMemo, useState } from 'react';

import { ArrowUpRight, Bookmark, Copy, PanelLeft, Trash2 } from 'lucide-react';
import { useSearchParams } from 'react-router';

import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { FilePreviewModal } from '@/features/reading/components/FilePreviewModal';
import { PassageReader } from '@/features/references/components/PassageReader';
import { ReferenceList } from '@/features/references/components/ReferenceList';
import { ReferenceReader } from '@/features/references/components/ReferenceReader';
import { useReferenceInbox } from '@/features/references/hooks/useReferenceInbox';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { locatorFromSource } from '@/shared/sources/passageLocator';
import { toast } from '@/stores/toastStore';
import type { ConversationMessageBookmarkDto } from '@/types';
import type { PassageReferenceDto } from '@/types/api/references';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';
import type { CapturedChatReference } from '@/utils/chatReferenceIndex';
import { mimeTypeForPath } from '@/utils/mimeTypes';


const SIDEBAR_COLLAPSED_KEY = 'references.sidebar.collapsed';

function readSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === '1';
  } catch {
    return false;
  }
}

function writeSidebarCollapsed(value: boolean): void {
  try {
    localStorage.setItem(SIDEBAR_COLLAPSED_KEY, value ? '1' : '0');
  } catch {
    // Ignore
  }
}

/**
 * Shell orchestrator for the reference inbox surface. Two-pane layout
 * (sidebar + reader), URL-driven selection via ?referenceId=, wires the
 * data hook's actions into navigation callbacks and toasts.
 * Spec §3, §10.
 */
export function ReferenceInbox() {
  const navigate = useAppNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedReferenceId = searchParams.get('referenceId');

  const [sidebarCollapsed, setSidebarCollapsed] = useState(readSidebarCollapsed);

  useEffect(() => {
    writeSidebarCollapsed(sidebarCollapsed);
  }, [sidebarCollapsed]);

  const state = useReferenceInbox({ requestedReferenceId });

  const [previewSource, setPreviewSource] = useState<SourceWithMetadata | null>(null);
  const [previewLocator, setPreviewLocator] = useState<PassageLocator | null>(null);
  const [previewOccurrence, setPreviewOccurrence] = useState<number | null>(null);

  const {
    selectedItem,
    selectedBookmark,
    selectedCapture,
    selectedSpace,
    selectedPayload,
    selectedId,
    isResolvingSelected,
    resolutionFailed,
    resolveCaptureDestination,
    captureReference,
    removeReference,
    saveAnnotations,
    savePassageAnnotations,
    removePassage,
    getPayload,
  } = state;

  const selectedPassage: PassageReferenceDto | null =
    selectedItem?.kind === 'passage' ? selectedItem.passage : null;

  // Sync selectedId back into URL (?referenceId=) without polluting history.
  useEffect(() => {
    // A linked reference may sit in a list that has not loaded yet; writing the
    // current selection now would replace the link with a different item.
    if (state.isRequestPending) return;
    const current = searchParams.get('referenceId');
    if (!selectedId) {
      // A deep link arrives before the list does. Stripping it on that first
      // render — when nothing is selected yet because nothing is loaded yet —
      // threw away the id the inbox was about to open. Only an inbox that has
      // finished loading with nothing in it clears the parameter.
      if (current && !state.isLoading && state.filteredItems.length === 0) {
        const next = new URLSearchParams(searchParams);
        next.delete('referenceId');
        setSearchParams(next, { replace: true });
      }
      return;
    }
    if (current !== selectedId) {
      const next = new URLSearchParams(searchParams);
      next.set('referenceId', selectedId);
      setSearchParams(next, { replace: true });
    }
  }, [searchParams, selectedId, setSearchParams, state.filteredItems.length, state.isLoading, state.isRequestPending]);

  // Toggle sidebar via ⌘\
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.shiftKey && e.key === '\\') {
        e.preventDefault();
        setSidebarCollapsed((v) => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const openBookmarkInChat = useCallback(
    (bookmark: ConversationMessageBookmarkDto) => {
      const params = new URLSearchParams({
        conversationId: bookmark.conversationId,
        messageId: bookmark.messageId,
      });
      navigate(`/chat?${params.toString()}`);
    },
    [navigate],
  );

  const openCapturedNote = useCallback(
    (reference: CapturedChatReference | null) => {
      if (!reference) {
        navigate('/journals');
        return;
      }
      const params = new URLSearchParams({
        noteId: reference.noteId,
        snapshotId: reference.snapshotId,
      });
      if (reference.journalId) {
        params.set('journalSpaceId', reference.journalId);
      }
      navigate(`/journals?${params.toString()}`);
    },
    [navigate],
  );

  const handleCopy = useCallback(
    async (bookmark: ConversationMessageBookmarkDto): Promise<boolean> => {
      try {
        const payload = await getPayload(bookmark);
        await navigator.clipboard.writeText(payload.content);
        return true;
      } catch (error) {
        const message = error instanceof Error ? error.message : 'Unknown error';
        toast.error('Failed to copy reference', { message });
        return false;
      }
    },
    [getPayload],
  );

  const handleCapture = useCallback(
    async (bookmark: ConversationMessageBookmarkDto): Promise<void> => {
      try {
        const result = await captureReference(bookmark);
        toast.success('Reference captured', {
          message: result ? `Saved to "${result.noteTitle}".` : 'Saved to Journals Inbox.',
          action: result
            ? {
                label: 'Open',
                onClick: () => openCapturedNote(result),
              }
            : undefined,
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : 'Unknown error';
        toast.error('Failed to capture reference', { message });
      }
    },
    [captureReference, openCapturedNote],
  );

  const handleDelete = useCallback(
    async (bookmark: ConversationMessageBookmarkDto): Promise<void> => {
      const ok = await removeReference(bookmark);
      if (ok) {
        toast.success('Reference removed');
      }
    },
    [removeReference],
  );

  const openPassageSource = useCallback((passage: PassageReferenceDto) => {
    setPreviewOccurrence(null);
    // `section` is the label the reader shows; `initialLocator` is what makes
    // it land on the saved passage rather than the top of the file.
    setPreviewLocator({
      text: passage.text,
      chunkId: passage.chunkId ?? undefined,
      label: passage.locator ?? undefined,
    });
    setPreviewSource({
      documentId: passage.documentId,
      chunkId: passage.chunkId ?? '',
      fileName: passage.fileName,
      filePath: passage.filePath,
      mimeType: mimeTypeForPath(passage.filePath),
      category: '',
      content: passage.text,
      excerpt: passage.text,
      highlights: [],
      section: passage.locator ?? undefined,
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: passage.createdAt,
    });
  }, []);

  const handleCopyPassage = useCallback(
    async (passage: PassageReferenceDto): Promise<boolean> => {
      try {
        await navigator.clipboard.writeText(passage.text);
        return true;
      } catch (error) {
        const message = error instanceof Error ? error.message : 'Unknown error';
        toast.error('Failed to copy reference', { message });
        return false;
      }
    },
    [],
  );

  const handleDeletePassage = useCallback(
    async (passage: PassageReferenceDto): Promise<void> => {
      const ok = await removePassage(passage);
      if (ok) {
        toast.success('Reference removed');
      }
    },
    [removePassage],
  );

  const handleViewSource = useCallback(
    (source: SourceWithMetadata, occurrence: number | null = null) => {
      // The preview modal is already mounted on this surface: open the file
      // rather than naming it. A control that only announces itself is a lie.
      const locator = locatorFromSource(source, source.chunkId || undefined, occurrence);
      setPreviewLocator(locator.text ? locator : null);
      setPreviewSource(source);
      setPreviewOccurrence(occurrence);
    },
    [],
  );

  const paletteCommands = useMemo<PaletteCommand[]>(
    () => [
      {
        id: 'references.openSource',
        label: 'Open the source document',
        group: 'References',
        icon: ArrowUpRight,
        enabled: selectedPassage !== null,
        run: () => {
          if (selectedPassage) openPassageSource(selectedPassage);
        },
      },
      {
        id: 'references.copy',
        label: 'Copy reference',
        group: 'References',
        icon: Copy,
        enabled: selectedItem !== null,
        run: async () => {
          if (selectedPassage) {
            await handleCopyPassage(selectedPassage);
            return;
          }
          if (selectedBookmark) await handleCopy(selectedBookmark);
        },
      },
      {
        id: 'references.delete',
        label: 'Delete reference',
        group: 'References',
        icon: Trash2,
        enabled: selectedItem !== null,
        run: async () => {
          if (selectedPassage) {
            await handleDeletePassage(selectedPassage);
            return;
          }
          if (selectedBookmark) await handleDelete(selectedBookmark);
        },
      },
    ],
    [
      handleCopy,
      handleCopyPassage,
      handleDelete,
      handleDeletePassage,
      openPassageSource,
      selectedBookmark,
      selectedItem,
      selectedPassage,
    ],
  );
  useRegisterPaletteCommands(paletteCommands);

  const selectedDestination = selectedBookmark
    ? resolveCaptureDestination(selectedBookmark)
    : null;

  // Show payload as null while resolving if cache empty to keep preview fallback clean.
  const effectivePayload = selectedPayload;
  // isResolvingSelected: not currently surfaced to reader body visually
  // because the body already falls back to preview; reserved for future indicator.
  void isResolvingSelected;

  return (
    <div className="relative flex h-full w-full min-w-0 overflow-hidden bg-bg text-text-primary">
      {sidebarCollapsed ? (
        <aside className="flex h-full w-12 shrink-0 flex-col items-center gap-1 border-r border-border-subtle bg-surface-sunken/70 py-2.5">
          <button
            type="button"
            onClick={() => setSidebarCollapsed(false)}
            className="row-hover pressable inline-flex h-8 w-8 items-center justify-center rounded-lg text-text-tertiary transition-colors duration-fast hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            aria-label="Expand sidebar"
            title="Expand sidebar (⌘\\)"
          >
            <PanelLeft className="h-4 w-4" strokeWidth={1.75} />
          </button>
          <div className="mt-1 flex h-8 w-8 items-center justify-center text-text-tertiary">
            <Bookmark className="h-4 w-4" strokeWidth={1.75} />
          </div>
        </aside>
      ) : (
        <ReferenceList
          state={state}
          onToggleCollapse={() => setSidebarCollapsed(true)}
          onOpenInOrigin={openBookmarkInChat}
          onCopy={(b) => void handleCopy(b)}
          onDelete={(b) => void handleDelete(b)}
          onOpenPassageSource={openPassageSource}
          onCopyPassage={(p) => void handleCopyPassage(p)}
          onDeletePassage={(p) => void handleDeletePassage(p)}
        />
      )}

      {selectedPassage ? (
        <PassageReader
          passage={selectedPassage}
          onSaveAnnotations={async (next) => savePassageAnnotations(selectedPassage, next)}
          onOpenSource={() => openPassageSource(selectedPassage)}
          onCopy={async () => handleCopyPassage(selectedPassage)}
          onDelete={() => void handleDeletePassage(selectedPassage)}
        />
      ) : (
      <ReferenceReader
        bookmark={selectedBookmark}
        space={selectedSpace}
        capture={selectedCapture}
        payload={effectivePayload}
        resolutionFailed={resolutionFailed}
        captureDestination={selectedDestination}
        onSaveAnnotations={async (next) => {
          if (!selectedBookmark) return false;
          return saveAnnotations(selectedBookmark, next);
        }}
        onOpenInChat={() => {
          if (selectedBookmark) openBookmarkInChat(selectedBookmark);
        }}
        onOpenConversation={() => {
          if (selectedBookmark) openBookmarkInChat(selectedBookmark);
        }}
        onOpenCapturedNote={() => openCapturedNote(selectedCapture)}
        onCapture={async () => {
          if (selectedBookmark) await handleCapture(selectedBookmark);
        }}
        onCopy={async () => {
          if (!selectedBookmark) return false;
          return handleCopy(selectedBookmark);
        }}
        onDelete={() => {
          if (selectedBookmark) void handleDelete(selectedBookmark);
        }}
        onViewSource={handleViewSource}
      />
      )}

      <FilePreviewModal
        isOpen={previewSource !== null}
        onClose={() => {
          setPreviewSource(null);
          setPreviewLocator(null);
          setPreviewOccurrence(null);
        }}
        source={previewSource}
        initialLocator={previewLocator}
        ownerKey={selectedBookmark ? `reference:${selectedBookmark.id}` : undefined}
        conversationId={selectedBookmark?.conversationId ?? null}
        occurrence={previewOccurrence}
      />
    </div>
  );
}
