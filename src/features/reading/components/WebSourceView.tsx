import { WebArticleView } from '@/features/reading/components/WebArticleView';
import { ReaderPageToggle, WebPageSnapshotView, type useWebPageMode } from '@/features/reading/snapshot';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';

interface WebSourceViewProps {
  source: SourceWithMetadata;
  /** The page's address, when the citation has one to open. */
  url: string | null;
  ownerKey?: string;
  citationContent?: string;
  occurrence: number | null;
  onActivePassageChange: (_text: string | null) => void;
  /** Compact reader presentation (overlay sheet or docked pane). */
  compact: boolean;
  /** Set only when a frozen copy of the page can exist for this conversation. */
  snapshotConversationId: string | null;
  snapshotUrl: string | null;
  webPageMode: ReturnType<typeof useWebPageMode>;
  initialLocator?: PassageLocator | null;
}

/**
 * A web citation: the article read from its saved text, and — when the
 * conversation may hold a frozen copy of the page — the toggle between that
 * reader and the page itself. External/import actions live once in
 * `SourceReaderFooter` so they are never duplicated in the article header.
 */
export const WebSourceView = ({
  source,
  url,
  ownerKey,
  citationContent,
  occurrence,
  onActivePassageChange,
  compact,
  snapshotConversationId,
  snapshotUrl,
  webPageMode,
  initialLocator,
}: WebSourceViewProps) => {
  const reader = (
    <WebArticleView
      url={url}
      source={source}
      ownerKey={ownerKey}
      citationContent={citationContent}
      occurrence={occurrence}
      onActivePassageChange={onActivePassageChange}
      initialLocator={initialLocator}
    />
  );
  if (!snapshotUrl) return reader;
  // Until the lookup answers, the default (Page if a frozen copy exists) is unknown.
  if (webPageMode.isResolving) return <div aria-busy="true" className="h-full" />;
  const toggle = (
    <ReaderPageToggle
      mode={webPageMode.mode}
      onChange={webPageMode.setMode}
      marked={occurrence !== null && occurrence !== undefined}
    />
  );
  if (webPageMode.mode === 'page') {
    return (
      <WebPageSnapshotView
        conversationId={snapshotConversationId ?? ''}
        url={snapshotUrl}
        compact={compact}
        toggle={toggle}
        onShowReader={() => webPageMode.setMode('reader')}
        autoCapture
      />
    );
  }
  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <div className="flex shrink-0 items-center">{toggle}</div>
      <div className="min-h-0 flex-1">{reader}</div>
    </div>
  );
};
