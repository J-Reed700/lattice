import { useEffect, useMemo, useState } from 'react';

import {
  ArrowUpRight,
  Loader2
} from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { formatRoleLabel, formatShortRelativeTime, isReferenceInboxEnabled } from '@/features/chat/components/sidebar/sidebarUtils';
import { useCapturedReferencesQuery, useSidebarBookmarksQuery } from '@/features/chat/hooks/workspaceQueries';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationMessageBookmarkDto } from '@/types';
import { scrollToMessage } from '@/utils/chatMessageNavigation';
import {
  chatReferenceKey,
  type CapturedChatReference
} from '@/utils/chatReferenceIndex';
import { handleAsyncEvent } from '@/utils/promiseHandlers';


const INITIAL_VISIBLE_REFERENCES = 20;
const REFERENCES_PAGE_STEP = 20;

export function SidebarReferences({ query, active }: { query: string; active: boolean }) {
  const navigate = useAppNavigate();
  const selectedSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const selectConversation = useConversationsStore((state) => state.selectConversation);
  const [referenceInboxEnabled] = useState(isReferenceInboxEnabled);
  const bookmarks = useSidebarBookmarksQuery(query, selectedSpaceId, active);
  const captures = useCapturedReferencesQuery(active && referenceInboxEnabled);
  const snippetResults = useMemo(() => bookmarks.data ?? [], [bookmarks.data]);
  const capturedReferenceIndex = useMemo(() => captures.data ?? new Map<string, CapturedChatReference>(), [captures.data]);
  const isLoadingSnippets = bookmarks.isLoading;
  const isLoadingCaptureIndex = captures.isFetching;
  const [selectedSnippetId, setSelectedSnippetId] = useState<string | null>(null);
  const [snippetRoleFilter, setSnippetRoleFilter] = useState<'all' | 'assistant' | 'user' | 'system'>('all');
  const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE_REFERENCES);

  useEffect(() => {
    setVisibleCount(INITIAL_VISIBLE_REFERENCES);
  }, [query, selectedSpaceId, snippetRoleFilter]);
  const roleFilteredSnippets = useMemo(() => {
    if (snippetRoleFilter === 'all') return snippetResults;
    return snippetResults.filter((snippet) => snippet.messageRole === snippetRoleFilter);
  }, [snippetResults, snippetRoleFilter]);

  const filteredSnippets = roleFilteredSnippets;

  const snippetCaptureStats = useMemo(() => {
    const total = roleFilteredSnippets.length;
    if (total === 0) {
      return { total: 0, captured: 0, pending: 0 };
    }
    const captured = roleFilteredSnippets.reduce((count, snippet) => {
      const key = chatReferenceKey(snippet.conversationId, snippet.messageId);
      return capturedReferenceIndex.has(key) ? count + 1 : count;
    }, 0);
    return {
      total,
      captured,
      pending: Math.max(0, total - captured),
    };
  }, [capturedReferenceIndex, roleFilteredSnippets]);

  useEffect(() => {
    if (filteredSnippets.length === 0) {
      setSelectedSnippetId(null);
      return;
    }

    const resolved = filteredSnippets.find((snippet) => snippet.id === selectedSnippetId) ?? filteredSnippets[0];
    setSelectedSnippetId(resolved.id);
  }, [filteredSnippets, selectedSnippetId]);

  const openSnippet = async (bookmark: ConversationMessageBookmarkDto) => {
    await selectConversation(bookmark.conversationId);
    scrollToMessage(bookmark.messageId);
  };

  const getCapturedSnippetReference = (
    bookmark: Pick<ConversationMessageBookmarkDto, 'conversationId' | 'messageId'>
  ): CapturedChatReference | null => {
    const key = chatReferenceKey(bookmark.conversationId, bookmark.messageId);
    return capturedReferenceIndex.get(key) ?? null;
  };

  if (!active) return null;

  return (
    <div className="border-b border-border-subtle pb-2">
      <div className="flex items-center gap-3 px-4 pb-2 pt-3 text-xs">
        {([
          ['all', 'All'],
          ['assistant', 'Assistant'],
          ['user', 'You'],
          ['system', 'System'],
        ] as const).map(([value, label]) => (
          <button
            key={value}
            onClick={() => setSnippetRoleFilter(value)}
            className={`transition-colors duration-fast ${snippetRoleFilter === value
              ? 'text-text-primary'
              : 'text-text-tertiary hover:text-text-primary'
              }`}
          >
            {label}
          </button>
        ))}
      </div>

      <div className="flex items-center justify-between gap-2 px-4 pb-2 text-xs">
        {referenceInboxEnabled ? (
          <span className="flex min-w-0 items-center gap-1 truncate text-text-muted">
            {isLoadingCaptureIndex && <Loader2 className="h-3 w-3 shrink-0 animate-spin" />}
            {snippetCaptureStats.total} {snippetCaptureStats.total === 1 ? 'reference' : 'references'}
            {snippetCaptureStats.captured > 0 ? ` · ${snippetCaptureStats.captured} captured` : ''}
          </span>
        ) : (
          <span />
        )}
        <button
          onClick={() => navigate('/references')}
          className="shrink-0 text-text-secondary transition-colors duration-fast hover:text-text-primary"
        >
          Open References
        </button>
      </div>

      {isLoadingSnippets ? (
        <div className="flex h-12 items-center justify-center text-text-muted">
          <Loader2 className="h-4 w-4 animate-spin" />
        </div>
      ) : filteredSnippets.length === 0 ? (
        <p className="px-4 py-3 text-xs text-text-muted">
          {roleFilteredSnippets.length === 0
            ? 'No references yet.'
            : 'No matches in this filter.'}
        </p>
      ) : (
        <div>
          {filteredSnippets.slice(0, visibleCount).map((bookmark) => {
            const isSelected = bookmark.id === selectedSnippetId;
            const capturedReference = referenceInboxEnabled
              ? getCapturedSnippetReference(bookmark)
              : null;
            return (
              <div
                key={bookmark.id}
                className={`group relative mx-2 my-0.5 rounded-lg transition-[background-color,box-shadow] duration-fast ${
                  isSelected
                    ? 'bg-surface shadow-sm ring-1 ring-border-subtle dark:bg-surface-overlay'
                    : 'row-hover'
                }`}
              >
                <button
                  onClick={() => setSelectedSnippetId(bookmark.id)}
                  className="w-full px-2.5 py-2.5 text-left"
                >
                  <p className={`truncate text-sm text-text-primary ${isSelected ? 'font-medium' : ''}`}>
                    {bookmark.title || bookmark.conversationTitle}
                  </p>
                  <p className="mt-0.5 truncate text-xs text-text-muted">
                    {formatRoleLabel(bookmark.messageRole)}
                    {capturedReference ? ' · Captured' : ''}
                    {' · '}
                    {formatShortRelativeTime(bookmark.createdAt)}
                  </p>
                  <p className="mt-0.5 truncate text-xs text-text-tertiary">
                    {bookmark.messagePreview}
                  </p>
                </button>
                <div className="pointer-events-none absolute right-2 top-1.5 flex items-center gap-0.5 rounded-md bg-surface pl-1 opacity-0 shadow-sm ring-1 ring-border-subtle transition-opacity duration-fast group-hover:pointer-events-auto group-hover:opacity-100">
                  <IconButton
                    label="Open in chat"
                    onClick={handleAsyncEvent(() => openSnippet(bookmark))}
                  >
                    <ArrowUpRight />
                  </IconButton>
                </div>
              </div>
            );
          })}
          {filteredSnippets.length > visibleCount && (
            <div className="px-4 pt-1.5">
              <button
                type="button"
                onClick={() => setVisibleCount((prev) => prev + REFERENCES_PAGE_STEP)}
                className="text-xs font-medium text-text-secondary transition-colors duration-fast hover:text-text-primary"
              >
                Show more ({filteredSnippets.length - visibleCount} remaining)
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
