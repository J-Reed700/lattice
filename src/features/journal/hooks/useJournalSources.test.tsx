import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook as renderBareHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';

import VaultAPI from '@/lib/api';
import { parseMessageMetadataSources } from '@/shared/conversations/sourceMetadata';
import { deferred } from '@/tests/deferred';
import type { SnapshotMessage } from '@/types/api/dailyNotes';

import { collectEntrySources, getSourceOpenUrl, useJournalSources } from './useJournalSources';

function message(sources: unknown[], role: SnapshotMessage['role'] = 'assistant'): SnapshotMessage {
  return { id: crypto.randomUUID(), role, content: 'Reply', createdAt: '2026-10-08T12:00:00Z', metadata: JSON.stringify({ sources }) };
}
vi.mock('@/lib/api', () => {
  const api = { getConversationMessages: vi.fn() };
  return { default: api, VaultAPI: api };
});
type MessagesResult = Awaited<ReturnType<typeof VaultAPI.getConversationMessages>>;
const read = (messages: SnapshotMessage[]) => ({ ok: true, data: { messages, total: messages.length } } as unknown as MessagesResult);
const stored: Record<string, SnapshotMessage[]> = {};
const renderHook = <P, R>(hook: (_props: P) => R, options: { initialProps: P }) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return renderBareHook(hook, { ...options, wrapper });
};

beforeEach(() => {
  vi.resetAllMocks();
  for (const key of Object.keys(stored)) delete stored[key];
  vi.mocked(VaultAPI.getConversationMessages).mockImplementation(async (id) => read(stored[id] ?? []));
});

const source = { documentId: 'doc-a', filePath: '/docs/café.md', fileName: 'café.md', excerpt: 'Saved evidence', score: 0.7 };

it.each([null, undefined, '', '{broken', 'null', '42', '[]', '{}', '{"sources":{}}', '{"sourceReferences":[]}'])('treats malformed, absent, or legacy metadata %s as having no references', metadata => {
  expect(parseMessageMetadataSources(metadata)).toEqual([]);
});

it('reads metadata.sources without losing exact path or document identity', () => {
  const [parsed] = parseMessageMetadataSources(JSON.stringify({ sources: [source] }));
  expect(parsed).toMatchObject({ ...source, category: 'Unknown', mimeType: 'text/plain' });
});

it('normalizes legacy field names, finite scores and whole content', () => {
  const [parsed] = parseMessageMetadataSources(JSON.stringify({ sources: [{ document_id: ' doc-a ', file_path: ' https://example.org/page ', file_name: ' Page ', mime_type: 'text/html', content: 'x'.repeat(700), score: '0.9' }] }));
  expect(parsed).toMatchObject({ documentId: 'doc-a', filePath: 'https://example.org/page', fileName: 'Page', mimeType: 'text/html', category: 'Web Article', score: 0.9 });
  expect(parsed.content).toHaveLength(700);
});

it('preserves sparse citation IDs independently of source order', () => {
  const parsed = parseMessageMetadataSources(JSON.stringify({ sources: [
    { ...source, citationId: 7 },
    { ...source, citation_id: 2 },
    { ...source, citationId: -1 },
  ] }));
  expect(parsed.map(item => item.citationId)).toEqual([7, 2, undefined]);
});

it('ignores non-object entries and arrays inside a sources list', () => {
  expect(parseMessageMetadataSources(JSON.stringify({ sources: [null, 0, true, 'source', [], source] }))).toHaveLength(1);
});

it('derives a readable name and safely defaults malformed optional fields', () => {
  const [named, unnamed] = parseMessageMetadataSources(JSON.stringify({ sources: [{ uri: '/資料/notes.txt' }, { fileName: ' ', filePath: 123, excerpt: false, score: null }] }));
  expect(named).toMatchObject({ fileName: '/資料/notes.txt', filePath: '/資料/notes.txt' });
  expect(unnamed).toMatchObject({ documentId: 'source:unknown://source', fileName: 'unknown://source', filePath: 'unknown://source', excerpt: undefined, score: 0 });
});

it('merges repeated references without merging different document versions', () => {
  const collected = collectEntrySources([
    message([{ ...source, excerpt: '', category: '', score: 0.2 }]),
    message([{ ...source, mimeType: 'text/markdown', score: 0.9 }]),
    message([{ ...source, documentId: 'doc-b', score: 0.5 }]),
  ]);
  expect(collected).toHaveLength(2);
  expect(collected[0]).toMatchObject({ documentId: 'doc-a', score: 0.9, excerpt: 'Saved evidence', category: 'Unknown', mimeType: 'text/markdown' });
  expect(collected[1].documentId).toBe('doc-b');
});

it('uses filename order to break equal scores deterministically', () => {
  const collected = collectEntrySources([message([{ ...source, fileName: 'z.md' }, { ...source, fileName: 'a.md' }])]);
  expect(collected.map(item => item.fileName)).toEqual(['a.md', 'z.md']);
});

it('opens web references through safe URLs and keeps local sources local', () => {
  const [web, local, unsafe] = parseMessageMetadataSources(JSON.stringify({ sources: [
    { ...source, filePath: 'https://example.org/evidence' }, source,
    { ...source, filePath: 'javascript:alert(1)' },
  ] }));
  expect(getSourceOpenUrl(web)).toBe('https://example.org/evidence');
  expect(getSourceOpenUrl(local)).toBeNull();
  expect(getSourceOpenUrl(unsafe)).toBeNull();
});

function options() {
  return {
    enabled: true, entries: [{ id: 'a', title: 'First', updatedAt: '2026-10-08', messageCount: 2 }, { id: 'b', title: 'Second', updatedAt: '2026-10-07', messageCount: 1 }],
    pinnedIds: new Set<string>(),
  };
}

it('does no work while disabled and reads each scanned entry once', async () => {
  const props = options();
  const slow = deferred<MessagesResult>();
  vi.mocked(VaultAPI.getConversationMessages).mockImplementation(async (id) => (id === 'b' ? slow.promise : read([])));
  const { result, rerender } = renderHook(useJournalSources, { initialProps: { ...props, enabled: false } });
  expect(VaultAPI.getConversationMessages).not.toHaveBeenCalled();
  expect(result.current).toEqual({ summaries: [], isLoading: false, scannedConversationCount: 0 });
  rerender({ ...props, enabled: true });
  expect(result.current.isLoading).toBe(true);
  rerender({ ...props, enabled: true });
  await act(async () => { slow.resolve({ ok: false, error: 'Database busy' } as MessagesResult); });
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(VaultAPI.getConversationMessages).toHaveBeenCalledTimes(2);
  expect(result.current.summaries).toEqual([]);
});

it('counts assistant citations but records each conversation once', async () => {
  stored.a = [message([source], 'user'), message([{ ...source, excerpt: '', score: 0.1 }]), message([source])];
  stored.b = [message([{ ...source, score: 0.9, mimeType: 'text/markdown' }])];
  const { result } = renderHook(useJournalSources, { initialProps: options() });
  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(result.current.summaries).toHaveLength(1);
  expect(result.current.summaries[0]).toMatchObject({ referenceCount: 3, conversationIds: ['a', 'b'], conversationTitles: ['First', 'Second'], score: 0.9, excerpt: 'Saved evidence', mimeType: 'text/markdown' });
});

it('scans all entries progressively in batches of 12 with pinned entries first, and stops advancing on cleanup', async () => {
  const props = options();
  props.entries = Array.from({ length: 30 }, (_, i) => ({
    id: `c-${i}`,
    title: `Entry ${i}`,
    updatedAt: new Date(Date.UTC(2026, 9, 30 - i)).toISOString(),
    messageCount: 1,
  }));
  props.pinnedIds.add('c-29');
  stored['c-28'] = [message([{ ...source, documentId: 'doc-old', fileName: 'archive.md', filePath: '/docs/archive.md' }])];

  const { result } = renderHook(useJournalSources, { initialProps: props });
  expect(result.current.scannedConversationCount).toBe(12);
  expect(VaultAPI.getConversationMessages).toHaveBeenCalledTimes(12);
  expect(VaultAPI.getConversationMessages).toHaveBeenNthCalledWith(1, 'c-29');

  await waitFor(() => expect(result.current.isLoading).toBe(false));
  expect(result.current.scannedConversationCount).toBe(30);
  expect(VaultAPI.getConversationMessages).toHaveBeenCalledTimes(30);
  expect(VaultAPI.getConversationMessages).toHaveBeenCalledWith('c-28');
  expect(result.current.summaries).toHaveLength(1);
  expect(result.current.summaries[0]).toMatchObject({
    documentId: 'doc-old',
    fileName: 'archive.md',
    conversationIds: ['c-28'],
  });
});

it('aborts remaining batches when unmounted while the first batch is still in flight', () => {
  const props = options();
  props.entries = Array.from({ length: 30 }, (_, i) => ({
    id: `u-${i}`,
    title: `Entry ${i}`,
    updatedAt: new Date(Date.UTC(2026, 9, 30 - i)).toISOString(),
    messageCount: 1,
  }));
  const pending = deferred<MessagesResult>();
  vi.mocked(VaultAPI.getConversationMessages).mockReturnValue(pending.promise);

  const { unmount } = renderHook(useJournalSources, { initialProps: props });
  expect(VaultAPI.getConversationMessages).toHaveBeenCalledTimes(12);
  unmount();
  expect(VaultAPI.getConversationMessages).not.toHaveBeenCalledWith('u-12');
});

it('finishes scanning all batches when reopened with warm cached queries', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 60_000 } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  const props = options();
  props.entries = Array.from({ length: 30 }, (_, i) => ({
    id: `warm-${i}`,
    title: `Warm ${i}`,
    updatedAt: new Date(Date.UTC(2026, 9, 30 - i)).toISOString(),
    messageCount: 1,
  }));
  stored['warm-29'] = [message([{ ...source, documentId: 'doc-warm', fileName: 'warm.md', filePath: '/docs/warm.md' }])];

  // First mount populates the React Query cache across all 3 batches (12 + 12 + 6).
  const first = renderBareHook(useJournalSources, { initialProps: props, wrapper });
  await waitFor(() => expect(first.result.current.isLoading).toBe(false));
  expect(first.result.current.scannedConversationCount).toBe(30);
  first.unmount();

  // Reopening with every batch already cached must still advance batchCount to 30
  // and clear isLoading rather than stalling after batch 2.
  const second = renderBareHook(useJournalSources, { initialProps: props, wrapper });
  await waitFor(() => expect(second.result.current.isLoading).toBe(false));
  expect(second.result.current.scannedConversationCount).toBe(30);
  expect(second.result.current.summaries).toHaveLength(1);
  expect(second.result.current.summaries[0].documentId).toBe('doc-warm');
});
