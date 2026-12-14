import { useId, useMemo, useState } from 'react';

import { useQuery } from '@tanstack/react-query';
import { BookOpen, Search, X } from 'lucide-react';

import { useApi } from '@/contexts/ApiContext';
import { useConversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { learningSpaceDocumentsKey } from '@/features/learning/api/learningQueryKeys';
import { useSpacesQuery } from '@/features/spaces/api/queries';
import { GENERAL_SPACE_ID } from '@/features/spaces/model/spaces';

export type LearningDocumentSelection = { id: string; title: string; spaceName: string };

const DOCUMENT_PICKER_PAGE_SIZE = 50;

export function LearningDocumentPicker({ selected, onChange, limit }: {
  selected: LearningDocumentSelection[];
  onChange: (documents: LearningDocumentSelection[]) => void;
  limit?: number;
}) {
  const api = useApi();
  const id = useId();
  const initialSpace = useConversationUiStore((state) => state.selectedSpaceId);
  const [spaceId, setSpaceId] = useState(initialSpace ?? GENERAL_SPACE_ID);
  const [search, setSearch] = useState('');
  const [fetchLimit, setFetchLimit] = useState(DOCUMENT_PICKER_PAGE_SIZE);
  const spaces = useSpacesQuery();
  const trimmedSearch = search.trim();
  const documents = useQuery({
    queryKey: learningSpaceDocumentsKey(spaceId, trimmedSearch, fetchLimit),
    queryFn: async () => {
      const result = await api.listSpaceDocuments(spaceId, null, trimmedSearch, fetchLimit);
      if (!result.ok) throw new Error(result.error);
      return result.data;
    },
    // Preserve loaded items while paging (`fetchLimit`), never across a Space or search change.
    placeholderData: (previousData, previousQuery) =>
      previousQuery?.queryKey[1] === spaceId && previousQuery?.queryKey[2] === trimmedSearch
        ? previousData
        : undefined,
    retry: false,
  });
  const spaceName = spaces.data?.find((space) => space.id === spaceId)?.name ?? (spaceId === GENERAL_SPACE_ID ? 'General' : 'Selected Space');
  const choices = spaces.data ?? [];
  const selectedIds = useMemo(() => new Set(selected.map((item) => item.id)), [selected]);
  const loadedCount = documents.data?.length ?? 0;
  const showMoreDocuments =
    loadedCount >= fetchLimit ||
    (documents.isFetching &&
      fetchLimit > DOCUMENT_PICKER_PAGE_SIZE &&
      loadedCount >= fetchLimit - DOCUMENT_PICKER_PAGE_SIZE);
  return <div className="space-y-3">
    <div className="grid gap-3 sm:grid-cols-[minmax(140px,1fr)_minmax(0,2fr)]">
      <label htmlFor={`${id}-space`} className="text-xs font-medium text-text-secondary">Document Space
        <select data-add-focus id={`${id}-space`} value={spaceId} onChange={(event) => { setSpaceId(event.target.value); setSearch(''); setFetchLimit(DOCUMENT_PICKER_PAGE_SIZE); }} className="mt-1.5 h-9 w-full rounded-lg border border-border-default bg-surface pl-3 pr-8 text-sm text-text-primary">
          {!choices.some((space) => space.id === GENERAL_SPACE_ID) && <option value={GENERAL_SPACE_ID}>General</option>}
          {!choices.some((space) => space.id === spaceId) && spaceId !== GENERAL_SPACE_ID && <option value={spaceId}>{spaceName}</option>}
          {choices.map((space) => <option key={space.id} value={space.id}>{space.name}</option>)}
        </select>
      </label>
      <label htmlFor={`${id}-search`} className="text-xs font-medium text-text-secondary">Find a document
        <div className="mt-1.5 flex h-9 items-center gap-2 rounded-lg border border-border-default bg-surface px-3 transition-colors focus-within:border-accent focus-within:ring-2 focus-within:ring-ring"><Search size={14} aria-hidden="true" className="text-text-muted" /><input id={`${id}-search`} value={search} onChange={(event) => { setSearch(event.target.value); setFetchLimit(DOCUMENT_PICKER_PAGE_SIZE); }} placeholder={`Search ${spaceName}`} className="min-w-0 flex-1 bg-transparent text-sm text-text-primary outline-hidden" /></div>
      </label>
    </div>
    <p className="text-xs leading-5 text-text-muted">Showing documents available to <strong className="font-medium text-text-secondary">{spaceName}</strong>. Only checked documents are used. You can choose materials from several Spaces.</p>
    {spaces.isError && <p role="alert" className="text-xs text-danger-fg">Spaces could not be loaded. <button type="button" onClick={() => void spaces.refetch()} className="underline">Retry Spaces</button></p>}
    {documents.isLoading ? <p role="status" className="py-4 text-sm text-text-muted">Loading documents from {spaceName}…</p> : documents.isError ? <p role="alert" className="rounded-lg border border-danger/25 bg-danger-muted p-3 text-sm text-danger-fg">{documents.error.message} <button type="button" onClick={() => void documents.refetch()} className="underline">Retry documents</button></p> : <div className="max-h-60 overflow-y-auto rounded-xl border border-border-subtle bg-bg/50 p-1.5">
      {documents.data?.length ? documents.data.map((document) => {
        const checked = selectedIds.has(document.documentId);
        return <label key={document.documentId} className="flex min-h-9 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-sm transition-colors hover:bg-surface"><input type="checkbox" checked={checked} disabled={!checked && limit != null && selected.length >= limit} onChange={(event) => onChange(event.target.checked ? [...selected, { id: document.documentId, title: document.fileName, spaceName }] : selected.filter((item) => item.id !== document.documentId))} className="accent-accent" /><BookOpen size={14} className="shrink-0 text-text-muted" /><span className="min-w-0 wrap-break-word text-text-secondary">{document.fileName}</span></label>;
      }) : <p className="p-3 text-sm leading-6 text-text-muted">{search ? 'No matching documents in this Space. Try another search or Space.' : 'No indexed documents in this Space. Choose another Space, add a URL, or start from your topic.'}</p>}
    </div>}
    {showMoreDocuments && (
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-text-muted">
        <span>Showing the first {loadedCount} matches.</span>
        <button
          type="button"
          disabled={documents.isFetching}
          onClick={() => setFetchLimit((prev) => prev + DOCUMENT_PICKER_PAGE_SIZE)}
          className="font-medium text-accent hover:underline disabled:opacity-50"
        >
          {documents.isFetching ? 'Loading…' : 'Show more documents'}
        </button>
      </div>
    )}
    {selected.length > 0 && <div aria-label="Selected course documents" className="rounded-xl border border-accent/25 bg-accent-muted/25 p-3"><p className="mb-2 text-xs font-semibold text-text-primary">{selected.length}{limit != null ? ` of ${limit}` : ''} documents selected</p><div className="flex flex-wrap gap-2">{selected.map((document) => <button key={document.id} type="button" onClick={() => onChange(selected.filter((item) => item.id !== document.id))} aria-label={`Remove ${document.title}`} className="inline-flex min-h-8 max-w-full items-center gap-2 rounded-lg border border-border-default bg-surface px-2.5 py-1 text-left text-xs text-text-secondary transition-colors hover:border-border-strong hover:text-text-primary"><span className="min-w-0 wrap-break-word">{document.title} <span className="text-text-muted">· {document.spaceName}</span></span><X size={12} className="shrink-0" /></button>)}</div></div>}
  </div>;
}
