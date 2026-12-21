import { useMemo } from 'react';

import { Bookmark } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { attachAnchoredOccurrences } from '@/features/reading/citations';
import { SourceCitations } from '@/features/reading/components/SourceCitations';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { ReferenceActionRail } from '@/features/references/components/ReferenceActionRail';
import { ReferenceAnnotationStrip } from '@/features/references/components/ReferenceAnnotationStrip';
import { ReferenceBody } from '@/features/references/components/ReferenceBody';
import { ReferenceHeader } from '@/features/references/components/ReferenceHeader';
import type { CaptureDestination } from '@/features/references/hooks/useReferenceInbox';
import type { ConversationMessageBookmarkDto } from '@/types';
import type { ConversationSpaceDto } from '@/types/api/conversation';
import type { SourceWithMetadata } from '@/types/conversation';
import type { BookmarkPayload } from '@/utils/chatBookmarks';
import type { CapturedChatReference } from '@/utils/chatReferenceIndex';


interface ReferenceReaderProps {
  bookmark: ConversationMessageBookmarkDto | null;
  space: ConversationSpaceDto | null;
  capture: CapturedChatReference | null;
  payload: BookmarkPayload | null;
  resolutionFailed: boolean;
  captureDestination: CaptureDestination | null;
  onSaveAnnotations: (next: {
    title: string | null;
    note: string | null;
  }) => Promise<boolean>;
  onOpenInChat: () => void;
  onOpenConversation: () => void;
  onOpenCapturedNote: () => void;
  onCapture: () => Promise<void>;
  onCopy: () => Promise<boolean>;
  onDelete: () => void;
  onViewSource: (source: SourceWithMetadata, occurrence?: number | null) => void;
}

/**
 * Main reader pane: centered reading column containing header, body,
 * citations, annotation strip, and action rail. Spec §5.
 */
export function ReferenceReader({
  bookmark,
  space,
  capture,
  payload,
  resolutionFailed,
  captureDestination,
  onSaveAnnotations,
  onOpenInChat,
  onOpenConversation,
  onOpenCapturedNote,
  onCapture,
  onCopy,
  onDelete,
  onViewSource,
}: ReferenceReaderProps) {
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const enrichedSources = useMemo(
    () => attachAnchoredOccurrences(payload?.sources ?? [], payload?.reply),
    [payload?.sources, payload?.reply],
  );
  const enrichedPayload = useMemo(
    () => (payload ? { ...payload, sources: enrichedSources } : null),
    [payload, enrichedSources],
  );

  if (!bookmark) {
    return (
      <main className="relative flex min-h-0 flex-1 flex-col overflow-y-auto bg-bg">
        <EmptyState
          className="flex-1"
          icon={<Bookmark strokeWidth={1.65} />}
          title="Your reference shelf."
          description="Messages you bookmark in Chat and passages you save while reading collect here."
          asPageHeading
        />
      </main>
    );
  }

  const sources = enrichedSources;
  const captureLabel = resolveCaptureLabel(captureDestination);

  return (
    <main className="relative flex min-h-0 flex-1 flex-col overflow-y-auto bg-bg">
      <div className="mx-auto flex w-full max-w-[740px] flex-1 flex-col px-8 pt-8 pb-16">
        <ReferenceHeader
          bookmark={bookmark}
          space={space}
          capture={capture}
          onOpenConversation={onOpenConversation}
          onOpenCapturedNote={onOpenCapturedNote}
        />
        <ReferenceBody
          bookmark={bookmark}
          payload={enrichedPayload}
          resolutionFailed={resolutionFailed}
          onViewSource={onViewSource}
        />
        {showCitations && sources.length > 0 && (
          <div className="mt-6">
            <SourceCitations
              sources={sources}
              onViewSource={(src, occ) => onViewSource(src, occ ?? null)}
            />
          </div>
        )}
        <ReferenceAnnotationStrip
          id={bookmark.id}
          title={bookmark.title}
          note={bookmark.note}
          onSave={onSaveAnnotations}
        />
        <p className="mt-6 text-xs text-text-muted">
          Lattice uses your saved references in future answers.
        </p>
        <ReferenceActionRail
          isCaptured={Boolean(capture)}
          captureDestinationLabel={captureLabel}
          onOpenInChat={onOpenInChat}
          onCopy={onCopy}
          onCapture={onCapture}
          onOpenCapturedNote={onOpenCapturedNote}
          onDelete={onDelete}
        />
      </div>
    </main>
  );
}

function resolveCaptureLabel(destination: CaptureDestination | null): string {
  if (!destination) return 'Capture reference';
  if (destination.type === 'journal' && destination.space) {
    return `Capture to journal "${destination.space.name}"`;
  }
  return "Capture to today's Research Inbox";
}
