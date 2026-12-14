import { useEffect, useMemo, useState } from 'react';

import { useQueries, type UseQueryResult } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import {
  journalEntryMessagesQueryOptions,
  type JournalEntrySummary,
} from '@/features/journal/hooks/useJournalEntries';
import { parseMessageMetadataSources } from '@/shared/conversations/sourceMetadata';
import type { SnapshotMessage } from '@/types/api/dailyNotes';
import type { SourceWithMetadata } from '@/types/conversation';
import { getSourceExternalUrl } from '@/utils/sourcePreview';

const JOURNAL_SOURCE_SCAN_BATCH_SIZE = 12;

export interface JournalSourceSummary {
  key: string;
  documentId: string | null;
  fileName: string;
  filePath: string;
  category: string;
  mimeType: string;
  excerpt: string;
  score: number;
  referenceCount: number;
  conversationIds: string[];
  conversationTitles: string[];
}

export function collectEntrySources(messages: SnapshotMessage[]): SourceWithMetadata[] {
  const byKey = new Map<string, SourceWithMetadata>();
  for (const message of messages) {
    const sources = parseMessageMetadataSources(message.metadata);
    for (const source of sources) {
      const key = `${source.documentId}|${source.filePath}|${source.fileName}`;
      const existing = byKey.get(key);
      if (!existing) {
        byKey.set(key, { ...source });
        continue;
      }
      if (source.score > existing.score) existing.score = source.score;
      if (!existing.excerpt && source.excerpt) existing.excerpt = source.excerpt;
      if (!existing.content && source.content) existing.content = source.content;
      if (!existing.webSnapshot && source.webSnapshot) existing.webSnapshot = source.webSnapshot;
      if (existing.mimeType === 'text/plain' && source.mimeType !== 'text/plain') {
        existing.mimeType = source.mimeType;
      }
      if (existing.category === 'Unknown' && source.category !== 'Unknown') {
        existing.category = source.category;
      }
    }
  }
  return [...byKey.values()].sort((a, b) => {
    if (a.score !== b.score) return b.score - a.score;
    return a.fileName.localeCompare(b.fileName);
  });
}

export function getSourceOpenUrl(
  source: Pick<SourceWithMetadata, 'documentId' | 'filePath' | 'category' | 'mimeType'> | JournalSourceSummary,
): string | null {
  return getSourceExternalUrl({
    filePath: source.filePath,
    path: source.documentId?.startsWith('web:') ? source.documentId.slice(4) : undefined,
    documentId: source.documentId,
    category: source.category,
    mimeType: source.mimeType,
  });
}

export interface UseJournalSourcesResult {
  summaries: JournalSourceSummary[];
  scannedConversationCount: number;
  isLoading: boolean;
}

/** Each scanned entry's messages in scan order, and whether any is still unread. */
function combineScannedMessages(results: UseQueryResult<SnapshotMessage[]>[]) {
  return {
    messages: results.map((result) => result.data),
    isLoading: results.some((result) => result.isPending),
  };
}

/**
 * Aggregates assistant-cited sources progressively across all journal entries
 * in small async batches, yielding between batches and stopping on cleanup.
 */
export function useJournalSources(options: {
  entries: JournalEntrySummary[];
  pinnedIds: Set<string>;
  enabled: boolean;
}): UseJournalSourcesResult {
  const api = useApi();
  const { entries, pinnedIds, enabled } = options;
  const [batchCount, setBatchCount] = useState(1);

  useEffect(() => {
    if (!enabled || entries.length === 0) {
      setBatchCount(1);
    }
  }, [enabled, entries.length]);

  const scanConversations = useMemo(() => {
    if (!enabled || entries.length === 0) return [];
    return [...entries]
      .map((entry, index) => ({ entry, index, pinned: pinnedIds.has(entry.id) }))
      .sort((a, b) => {
        if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
        const aT = new Date(a.entry.updatedAt).getTime();
        const bT = new Date(b.entry.updatedAt).getTime();
        if (!Number.isNaN(aT) && !Number.isNaN(bT) && aT !== bT) return bT - aT;
        return a.index - b.index;
      })
      .map((item) => item.entry);
  }, [enabled, entries, pinnedIds]);

  const activeLimit = enabled
    ? Math.min(scanConversations.length, batchCount * JOURNAL_SOURCE_SCAN_BATCH_SIZE)
    : 0;
  const activeConversations = useMemo(
    () => scanConversations.slice(0, activeLimit),
    [scanConversations, activeLimit],
  );

  const scanned = useQueries({
    queries: activeConversations.map((entry) => journalEntryMessagesQueryOptions(entry.id, api)),
    combine: combineScannedMessages,
  });
  const scannedMessages = scanned.messages;
  const hasMoreBatches = enabled && activeLimit < scanConversations.length;

  useEffect(() => {
    if (!hasMoreBatches || scanned.isLoading) return;
    const timer = setTimeout(() => {
      setBatchCount((prev) => prev + 1);
    }, 0);
    return () => clearTimeout(timer);
  }, [hasMoreBatches, scanned.isLoading, activeLimit]);

  const summaries = useMemo(() => {
    if (!enabled || activeConversations.length === 0) return [];
    const byKey = new Map<string, JournalSourceSummary>();
    for (const [index, conversation] of activeConversations.entries()) {
      const messages = scannedMessages[index];
      if (!messages || messages.length === 0) continue;
      for (const message of messages) {
        if (message.role !== 'assistant') continue;
        const sources = parseMessageMetadataSources(message.metadata);
        for (const source of sources) {
          const excerpt = (source.excerpt ?? source.content).trim();
          const key = `${source.documentId}|${source.filePath}|${source.fileName}`;
          const existing = byKey.get(key);
          if (!existing) {
            byKey.set(key, {
              key,
              documentId: source.documentId,
              fileName: source.fileName,
              filePath: source.filePath,
              category: source.category,
              mimeType: source.mimeType,
              excerpt,
              score: source.score,
              referenceCount: 1,
              conversationIds: [conversation.id],
              conversationTitles: [conversation.title],
            });
            continue;
          }
          existing.referenceCount += 1;
          if (source.score > existing.score) existing.score = source.score;
          if (!existing.excerpt && excerpt) existing.excerpt = excerpt;
          if (!existing.documentId && source.documentId) existing.documentId = source.documentId;
          if (existing.mimeType === 'text/plain' && source.mimeType !== 'text/plain') {
            existing.mimeType = source.mimeType;
          }
          if (existing.category === 'Unknown' && source.category !== 'Unknown') {
            existing.category = source.category;
          }
          if (!existing.conversationIds.includes(conversation.id)) {
            existing.conversationIds.push(conversation.id);
            existing.conversationTitles.push(conversation.title);
          }
        }
      }
    }
    return [...byKey.values()].sort((a, b) => {
      if (a.referenceCount !== b.referenceCount) return b.referenceCount - a.referenceCount;
      if (a.score !== b.score) return b.score - a.score;
      return a.fileName.localeCompare(b.fileName);
    });
  }, [enabled, activeConversations, scannedMessages]);

  return {
    summaries,
    scannedConversationCount: activeConversations.length,
    isLoading: scanned.isLoading || hasMoreBatches,
  };
}
