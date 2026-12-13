import { useMemo, useState } from 'react';

import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  FileText,
  MessageSquare,
  MoreHorizontal,
} from 'lucide-react';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { useApi } from '@/contexts/ApiContext';
import { fetchConversationSpaceId } from '@/features/journal/api/queries';
import { InsightMessage } from '@/features/journal/components/InsightMessage';
import type { JournalEntrySummary } from '@/features/journal/hooks/useJournalEntries';
import {
  collectEntrySources,
  getSourceOpenUrl,
  type JournalSourceSummary,
} from '@/features/journal/hooks/useJournalSources';
import { CitationVisibilityToggle } from '@/features/reading/components/CitationVisibilityToggle';
import { FilePreviewModal } from '@/features/reading/components/FilePreviewModal';
import {
  fromJournalSource,
  type ResolvedReaderTarget,
} from '@/features/reading/model/sourceAdapter';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { locatorFromSource } from '@/shared/sources/passageLocator';
import type { SnapshotMessage } from '@/types/api/dailyNotes';
import type { SourceWithMetadata } from '@/types/conversation';


interface EntryFromConversationProps {
  entry: JournalEntrySummary | null;
  messages: SnapshotMessage[];
  isLoading: boolean;
  crossEntrySources: JournalSourceSummary[];
  crossEntryLoading: boolean;
  scannedConversationCount: number;
  onJumpToEntry: (entryId: string) => void;
  onNotify: (tone: 'info' | 'success' | 'error', message: string) => void;
  /** Rendered inside the context rail: always open, titled with the entry. */
  embedded?: boolean;
}

/**
 * Trailing "From this conversation" region: insights (assistant messages),
 * sources for this entry, and the cross-entry sources expansion.
 * Spec §6.
 */
export function EntryFromConversation({
  entry,
  messages,
  isLoading,
  crossEntrySources,
  crossEntryLoading,
  scannedConversationCount,
  onJumpToEntry,
  onNotify,
  embedded = false,
}: EntryFromConversationProps) {
  const api = useApi();
  const prefersReducedMotion = useReducedMotion();
  const navigate = useAppNavigate();
  const [isExpanded, setIsExpanded] = useState(false);
  const [isInsightsExpanded, setIsInsightsExpanded] = useState(embedded);
  const [isCrossEntryExpanded, setIsCrossEntryExpanded] = useState(false);
  const [isMoreOpen, setIsMoreOpen] = useState(false);

  const createConversation = useConversationsStore((s) => s.createConversation);
  const addConversationWebSource = useConversationsStore((s) => s.addConversationWebSource);

  const conversationId = entry?.id;
  const assistantMessages = useMemo(
    () => messages.filter((m) => m.role === 'assistant'),
    [messages],
  );
  const entrySources = useMemo(() => collectEntrySources(messages), [messages]);
  const readerTargets = useMemo<ResolvedReaderTarget[]>(
    () =>
      entrySources.map((source) => ({
        source: {
          ...source,
          conversationId: source.conversationId ?? conversationId,
        },
        locator: locatorFromSource(source, source.chunkId),
      })),
    [entrySources, conversationId],
  );
  const [previewTarget, setPreviewTarget] = useState<{
    target: ResolvedReaderTarget;
    index?: number;
    occurrence: number | null;
    ownerKey?: string;
  } | null>(null);

  const openTarget = (
    target: ResolvedReaderTarget,
    occurrence: number | null = null,
    ownerKey?: string,
  ) => {
    const idx = readerTargets.findIndex(
      (r) =>
        (r.source.documentId && r.source.documentId === target.source.documentId) ||
        (r.source.filePath && r.source.filePath === target.source.filePath),
    );
    setPreviewTarget({
      target,
      index: idx >= 0 ? idx : undefined,
      occurrence,
      ownerKey,
    });
  };

  const openSource = (
    source: SourceWithMetadata,
    occurrence: number | null = null,
    ownerKey?: string,
  ) => {
    openTarget(
      {
        source: {
          ...source,
          conversationId: source.conversationId ?? conversationId,
        },
        locator: locatorFromSource(source, source.chunkId, occurrence),
      },
      occurrence,
      ownerKey,
    );
  };

  const openCrossEntrySource = (summary: JournalSourceSummary) => {
    openTarget(fromJournalSource(summary, conversationId));
  };

  const startNewChatFromEntrySources = async () => {
    if (!entry) return;
    const sources = entrySources;
    if (sources.length === 0) {
      onNotify('error', 'No citation sources found for this journal entry yet.');
      return;
    }
    try {
      const titleBase = entry.title.trim() || 'Journal Entry';
      const conversationTitle = `Sources · ${titleBase}`;
      // A chat about this entry's sources searches what the entry searched.
      // Read from the saved row, not the sidebar's list, which may be showing
      // another space and would hand back nothing.
      const entrySpaceId = await fetchConversationSpaceId(entry.id, api);
      const newConversationId = await createConversation(conversationTitle, entrySpaceId);

      const webSources = sources
        .map((source) => ({ source, url: getSourceOpenUrl(source) }))
        .filter(
          (item): item is { source: SourceWithMetadata; url: string } => Boolean(item.url),
        );
      const linkedResults = await Promise.all(
        webSources.map(({ source, url }) =>
          addConversationWebSource(newConversationId, url, {
            title: source.fileName,
            excerpt: source.excerpt || undefined,
            relevanceScore: source.score,
          }),
        ),
      );
      if (linkedResults.filter(Boolean).length === 0) {
        onNotify(
          'info',
          'Opened new chat. No web links were attached from this journal entry.',
        );
      }
      navigate(`/chat?conversationId=${encodeURIComponent(newConversationId)}`);
    } catch (error) {
      onNotify(
        'error',
        error instanceof Error ? error.message : 'Failed to start new chat from sources.',
      );
    }
  };

  if (!entry) {
    return embedded ? (
      <div className="px-1 py-10 text-center">
        <MessageSquare className="mx-auto mb-3 h-5 w-5 text-text-muted" strokeWidth={1.5} />
        <p className="text-ui font-medium text-text-secondary">No entry selected</p>
        <p className="mx-auto mt-1 max-w-[220px] text-xs leading-relaxed text-text-muted">
          Pick an entry from the list to read its replies and sources beside your page.
        </p>
      </div>
    ) : null;
  }

  const insightCount = assistantMessages.length;
  const sourceCount = entrySources.length;
  const hasAssistantYet = insightCount > 0;

  return (
    <>
      <section className={embedded ? '' : 'mt-12 border-t border-[hsl(var(--border-subtle))] pt-6'}>
      {embedded ? (
        <div className="mb-1">
          <h3 className="font-sans text-sm font-semibold leading-snug tracking-[-0.01em] text-text-primary">{entry.title}</h3>
          <p className="mt-1 text-xs text-text-muted">
            {isLoading && !hasAssistantYet
              ? 'Loading…'
              : !hasAssistantYet
                ? 'No replies yet'
                : `${insightCount} ${insightCount === 1 ? 'reply' : 'replies'} · ${sourceCount} ${sourceCount === 1 ? 'source' : 'sources'}`}
          </p>
          {/* Nothing to read yet: the one useful thing is to go and ask. */}
          {!isLoading && !hasAssistantYet ? (
            <button
              type="button"
              onClick={() => navigate(`/chat?conversationId=${encodeURIComponent(entry.id)}`)}
              className="pressable mt-4 inline-flex h-8 items-center gap-1.5 rounded-md border border-border-default bg-surface px-3 text-ui font-medium text-text-primary shadow-control transition-[background-color,border-color,scale] duration-fast hover:border-border-strong hover:bg-surface-raised"
            >
              <ArrowUpRight className="h-3.5 w-3.5" strokeWidth={1.75} />
              Continue in Chat
            </button>
          ) : null}
        </div>
      ) : null}
      <button
        type="button"
        onClick={() => setIsExpanded((v) => !v)}
        disabled={isLoading && !hasAssistantYet}
        className={`group w-full items-center justify-between text-sm text-[hsl(var(--text-tertiary))] hover:text-[hsl(var(--text-primary))] transition-colors duration-fast disabled:hover:text-[hsl(var(--text-tertiary))] ${embedded ? 'hidden' : 'flex'}`}
        aria-expanded={isExpanded || embedded}
      >
        <span>
          {isLoading && !hasAssistantYet ? (
            <span className="text-[hsl(var(--text-muted))]">
              Conversation · loading…
            </span>
          ) : !hasAssistantYet ? (
            <span className="text-[hsl(var(--text-muted))]">
              Conversation · no replies yet
            </span>
          ) : (
            <>
              Conversation <span aria-hidden="true">·</span> {insightCount}{' '}
              {insightCount === 1 ? 'reply' : 'replies'} <span aria-hidden="true">·</span> {sourceCount}{' '}
              {sourceCount === 1 ? 'source' : 'sources'}
            </>
          )}
        </span>
        {hasAssistantYet &&
          (isExpanded ? (
            <ChevronDown className="h-4 w-4" strokeWidth={1.75} />
          ) : (
            <ChevronRight className="h-4 w-4" strokeWidth={1.75} />
          ))}
      </button>

      <AnimatePresence initial={false}>
        {(isExpanded || embedded) && hasAssistantYet && (
          <motion.div
            key="from-conversation"
            initial={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
            animate={prefersReducedMotion ? undefined : { height: 'auto', opacity: 1 }}
            exit={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            className="overflow-hidden"
          >
            <div className="mt-4 flex items-center justify-between">
              <button
                type="button"
                onClick={() => setIsInsightsExpanded((v) => !v)}
                className="inline-flex items-center gap-1.5 text-xs text-[hsl(var(--text-tertiary))] hover:text-[hsl(var(--text-primary))] transition-colors duration-fast"
              >
                {isInsightsExpanded ? (
                  <ChevronDown className="h-3.5 w-3.5" strokeWidth={1.75} />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" strokeWidth={1.75} />
                )}
                Replies ({insightCount})
              </button>
              <div className="flex items-center gap-1">
                <CitationVisibilityToggle compact />
                <button
                  type="button"
                  onClick={() =>
                    navigate(`/chat?conversationId=${encodeURIComponent(entry.id)}`)
                  }
                  className="pressable inline-flex h-7 items-center gap-1 rounded-md px-2 text-xs font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <ArrowUpRight className="h-3.5 w-3.5" strokeWidth={1.75} />
                  Open in Chat
                </button>
                <Popover open={isMoreOpen} onOpenChange={setIsMoreOpen}>
                  <PopoverTrigger asChild>
                    <button
                      type="button"
                      className="pressable inline-flex h-7 w-7 items-center justify-center rounded-md text-text-tertiary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                      aria-label="More actions"
                    >
                      <MoreHorizontal className="h-[15px] w-[15px]" strokeWidth={1.75} />
                    </button>
                  </PopoverTrigger>
                  <PopoverContent align="end" className="w-56 rounded-xl p-1">
                    <button
                      type="button"
                      onClick={() => {
                        setIsMoreOpen(false);
                        void startNewChatFromEntrySources();
                      }}
                      className="flex h-7 w-full items-center gap-2 rounded-md px-2.5 text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <MessageSquare className="h-3.5 w-3.5 text-text-tertiary" strokeWidth={1.75} />
                      New chat from sources
                    </button>
                  </PopoverContent>
                </Popover>
              </div>
            </div>

            <AnimatePresence initial={false}>
              {isInsightsExpanded && (
                <motion.div
                  key="insights-body"
                  initial={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
                  animate={prefersReducedMotion ? undefined : { height: 'auto', opacity: 1 }}
                  exit={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
                  transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
                  className="overflow-hidden"
                >
                  <div className="mt-4 space-y-0">
                    {assistantMessages.map((message) => (
                      <InsightMessage
                        key={message.id}
                        message={message}
                        onOpenSource={(src, occ) => void openSource(src, occ ?? null, `insight:${message.id}`)}
                      />
                    ))}
                  </div>
                </motion.div>
              )}
            </AnimatePresence>

            {/* Sources for this entry */}
            {sourceCount > 0 && (
              <div className="mt-6">
                <p className="text-xxs uppercase tracking-[0.08em] text-[hsl(var(--text-muted))]">
                  Sources in this entry
                </p>
                <ul className="mt-3 space-y-2">
                  {entrySources.map((source) => (
                    <li key={`${source.documentId ?? ''}|${source.filePath}`}>
                      <button
                        type="button"
                        onClick={() => void openSource(source)}
                        className="group flex w-full items-start gap-2 rounded-sm px-2 py-1.5 text-left text-sm transition-colors duration-fast hover:bg-[hsl(var(--surface))]"
                      >
                        <FileText
                          className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[hsl(var(--text-tertiary))] group-hover:text-[hsl(var(--text-primary))] transition-colors duration-fast"
                          strokeWidth={1.75}
                        />
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-[hsl(var(--text-primary))]">
                            {source.fileName}
                          </span>
                          <span className="block truncate text-xs text-[hsl(var(--text-muted))]">
                            {source.filePath}
                          </span>
                        </span>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {/* Cross-entry sources expansion */}
            <div className="mt-6">
              <button
                type="button"
                onClick={() => setIsCrossEntryExpanded((v) => !v)}
                className="inline-flex items-center gap-1.5 text-xs text-[hsl(var(--text-tertiary))] hover:text-[hsl(var(--text-primary))] transition-colors duration-fast"
              >
                {isCrossEntryExpanded ? (
                  <ChevronDown className="h-3.5 w-3.5" strokeWidth={1.75} />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" strokeWidth={1.75} />
                )}
                View sources across all entries
              </button>
              <AnimatePresence initial={false}>
                {isCrossEntryExpanded && (
                  <motion.div
                    key="cross-entry-sources"
                    initial={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
                    animate={prefersReducedMotion ? undefined : { height: 'auto', opacity: 1 }}
                    exit={prefersReducedMotion ? undefined : { height: 0, opacity: 0 }}
                    transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
                    className="overflow-hidden"
                  >
                    <p className="mt-3 text-xxs uppercase tracking-[0.08em] text-[hsl(var(--text-muted))]">
                      Scanning {scannedConversationCount} recent entr
                      {scannedConversationCount === 1 ? 'y' : 'ies'}
                    </p>
                    {crossEntryLoading ? (
                      <p className="mt-3 text-xs text-[hsl(var(--text-muted))]">
                        Loading sources…
                      </p>
                    ) : crossEntrySources.length === 0 ? (
                      <p className="mt-3 text-xs text-[hsl(var(--text-muted))]">
                        No sources found across recent entries.
                      </p>
                    ) : (
                      <ul className="mt-3 space-y-2">
                        {crossEntrySources.map((source) => (
                          <li
                            key={source.key}
                            className="group flex items-start gap-1 rounded-sm px-2 py-1.5 transition-colors duration-fast hover:bg-[hsl(var(--surface))]"
                          >
                            <button
                              type="button"
                              onClick={() => openCrossEntrySource(source)}
                              className="flex min-w-0 flex-1 items-start gap-2 text-left text-sm focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                            >
                              <FileText
                                className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[hsl(var(--text-tertiary))] group-hover:text-[hsl(var(--text-primary))] transition-colors duration-fast"
                                strokeWidth={1.75}
                              />
                              <span className="min-w-0 flex-1">
                                <span className="block truncate text-[hsl(var(--text-primary))]">
                                  {source.fileName}
                                </span>
                                <span className="block truncate text-xs text-[hsl(var(--text-muted))]">
                                  Referenced in {source.conversationIds.length} entr
                                  {source.conversationIds.length === 1 ? 'y' : 'ies'}
                                </span>
                              </span>
                            </button>
                            {source.conversationIds.length > 0 && (
                              <button
                                type="button"
                                onClick={() => onJumpToEntry(source.conversationIds[0])}
                                className="shrink-0 rounded-sm px-2 py-0.5 text-xs text-[hsl(var(--text-tertiary))] hover:bg-[hsl(var(--surface-raised))] hover:text-[hsl(var(--text-primary))] transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                              >
                                Open entry
                              </button>
                            )}
                          </li>
                        ))}
                      </ul>
                    )}
                  </motion.div>
                )}
              </AnimatePresence>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </section>

      <FilePreviewModal
        isOpen={previewTarget !== null}
        onClose={() => setPreviewTarget(null)}
        source={previewTarget?.target.source ?? null}
        initialLocator={previewTarget?.target.locator ?? null}
        ownerKey={previewTarget?.ownerKey}
        conversationId={previewTarget?.target.source.conversationId ?? conversationId}
        occurrence={previewTarget?.occurrence ?? null}
        citations={previewTarget?.index !== undefined ? readerTargets.map((r) => r.source) : undefined}
        citationIndex={previewTarget?.index}
        onCitationIndexChange={(nextIdx) => {
          const next = readerTargets[nextIdx];
          if (next) setPreviewTarget({ target: next, index: nextIdx, occurrence: null });
        }}
      />
    </>
  );
}
