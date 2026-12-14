import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { BookOpen, Check, ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, Clock3, FileText, Globe2, Plus, RefreshCw, Search, ShieldAlert, Upload, X } from 'lucide-react';


import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { useApi } from '@/contexts/ApiContext';
import { progressLine, recheckLine } from '@/features/learning/lessons/review/claimReviewCopy';
import { addedByLabel } from '@/features/learning/lessons/review/claimReviewPresentation';
import { LearningDocumentPicker, type LearningDocumentSelection } from '@/features/learning/sources/LearningDocumentPicker';
import { SavedSourcePreview } from '@/features/learning/sources/SavedSourcePreview';
import { SourceCleanup } from '@/features/learning/sources/SourceCleanup';
import {
  EMPTY_SOURCE_PROGRAM_RUN,
  type SourceRetryOperation,
  useSourceRecheckStore,
} from '@/features/learning/sources/sourceRecheckStore';
import { SourceTrustSection } from '@/features/learning/sources/trust/SourceTrustSection';
import { TrustLevelChip } from '@/features/learning/sources/trust/TrustBadge';
import { LEVEL_WORD, TRUST_LEVELS } from '@/features/learning/sources/trust/trustPresentation';
import { useSourceTrust } from '@/features/learning/sources/trust/useSourceTrust';
import {
  useLearningSourceVersion,
  useLearningSourceWorkspace,
  useSearchLearningSources,
} from '@/features/learning/sources/useLearningSources';
import { useSavedSourceReader } from '@/features/learning/sources/useSavedSourceReader';
import { useReaderClosesWithOwner } from '@/features/reading/hooks/useReaderClosesWithOwner';
import { newId, unwrap } from '@/lib/api';
import type {
  AddLearningDocumentSourceRequestDto,
  AddLearningTextSourceRequestDto,
  AddLearningWebSourceRequestDto,
  AdoptLearningSourceVersionRequestDto,
  ClaimAttachProgressDto,
  LearningSourceLibraryItemDto,
  LearningSourcePolicy,
  LearningTrustLevel,
  RefreshLearningSourceRequestDto,
  UpdateLearningSourcePolicyRequestDto,
} from '@/lib/bindings';

type AddKind = 'web' | 'document' | 'paste';
type Filter = 'all' | 'updates' | 'pinned' | 'attention';
type RetryOperation = SourceRetryOperation;
const EMPTY_SOURCES: LearningSourceLibraryItemDto[] = [];
/** How many sources the Library list shows at once; the choice is kept across programs and restarts. */
export const SOURCE_PAGE_SIZES = [10, 25, 50, 100] as const;
export const SOURCE_PAGE_SIZE_KEY = 'studio.sources.pageSize';
const PAGER_BUTTON = 'grid h-6 w-6 shrink-0 place-items-center rounded-md border border-border-default bg-surface text-text-muted transition-colors hover:border-border-strong hover:text-text-primary disabled:opacity-40 disabled:hover:text-text-muted';

function readPageSize(): number {
  try {
    const saved = Number(localStorage.getItem(SOURCE_PAGE_SIZE_KEY));
    return (SOURCE_PAGE_SIZES as readonly number[]).includes(saved) ? saved : SOURCE_PAGE_SIZES[0];
  } catch { return SOURCE_PAGE_SIZES[0]; }
}
function writePageSize(size: number) {
  try { localStorage.setItem(SOURCE_PAGE_SIZE_KEY, String(size)); } catch { /* The choice still holds until the panel closes. */ }
}

function date(value: number) { const parsed = new Date(value); return Number.isNaN(parsed.getTime()) ? 'Date unavailable' : parsed.toLocaleString(); }
function sourceTitle(source: LearningSourceLibraryItemDto) { return source.activeVersion?.title ?? source.pendingVersion?.title ?? source.requestedUrl ?? (source.kind === 'document' ? 'Library document' : 'Untitled source'); }
function statusLabel(source: LearningSourceLibraryItemDto) {
  if (source.pendingVersionId) return 'Update available';
  if (source.latestCheck?.status === 'failed') return 'Check failed';
  if (source.activeVersion?.truncated || source.activeVersion?.extractionVersion.toLowerCase().includes('legacy')) return 'Incomplete capture';
  if (source.freshnessPolicy === 'fixed') return 'Pinned snapshot';
  if (source.activeVersion) return 'Stored for offline reading';
  return 'No saved version';
}
function isLegacy(source: LearningSourceLibraryItemDto) { return Boolean(source.activeVersion?.truncated || source.activeVersion?.extractionVersion.toLowerCase().includes('legacy')); }
function prettyPolicy(policy: LearningSourcePolicy) { return policy === 'before_use' ? 'Before use' : policy === 'fixed' ? 'Fixed snapshot' : 'Manual checks'; }

export function SourcesPanel({ programId, active = true, onOpenReview }: {
  programId: string;
  active?: boolean;
  /** Opens the review of the course's held lessons, after a new source re-checked their claims. */
  onOpenReview?: () => void;
}) {
  const api = useApi();
  const client = useQueryClient();
  const workspace = useLearningSourceWorkspace(programId);
  const runState = useSourceRecheckStore((store) => store.programRuns[programId] ?? EMPTY_SOURCE_PROGRAM_RUN);
  const setCheckWaitingInStore = useSourceRecheckStore((store) => store.setCheckWaiting);
  const setDismissedInStore = useSourceRecheckStore((store) => store.setDismissed);
  const runProgramOperation = useSourceRecheckStore((store) => store.runProgramOperation);
  const retryProgramOperation = useSourceRecheckStore((store) => store.retryProgramOperation);

  const { busy: mutationBusy, checkWaiting, recheckProgress, recheck, error: runError, conflict: runConflict, retryKind, retryItem, dismissed } = runState;
  const setCheckWaiting = (value: boolean) => setCheckWaitingInStore(programId, value);
  const setDismissed = (value: boolean) => setDismissedInStore(programId, value);

  const [selectedId, setSelectedId] = useState('');
  const [selectedVersionId, setSelectedVersionId] = useState('');
  const reader = useSavedSourceReader(programId);
  const readerOwner = `sources:${programId}`;
  useReaderClosesWithOwner(readerOwner);
  const [filter, setFilter] = useState<Filter>('all');
  const [levelFilter, setLevelFilter] = useState<LearningTrustLevel | 'any'>('any');
  const [query, setQuery] = useState('');
  const [searchText, setSearchText] = useState('');
  const [pageSize, setPageSize] = useState(readPageSize);
  // The page belongs to one filter and search; changing either starts again at page 1.
  const [listPage, setListPage] = useState(() => ({ key: `${filter}\n${levelFilter}\n${query}`, page: 1 }));
  const [addOpen, setAddOpen] = useState(false);
  const [addKind, setAddKind] = useState<AddKind>('web');
  const [webUrl, setWebUrl] = useState('');
  const [webPolicy, setWebPolicy] = useState<LearningSourcePolicy>('manual');
  const [selectedDocuments, setSelectedDocuments] = useState<LearningDocumentSelection[]>([]);
  const [pasteTitle, setPasteTitle] = useState('');
  const [pastePublisher, setPastePublisher] = useState('');
  const [pasteText, setPasteText] = useState('');
  const [formError, setFormError] = useState('');
  const preparedAddRef = useRef<RetryOperation | null>(null);
  const lastItemRef = useRef<RetryOperation | null>(retryItem);
  if (retryItem && retryItem !== lastItemRef.current) lastItemRef.current = retryItem;

  const operationMessage = dismissed ? '' : (runError ?? '');
  const reloadRequired = !dismissed && runConflict;
  const retryOperation = operationMessage && retryItem ? { kind: retryKind ?? '' } : null;
  const addTriggerRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);

  const executeSourceOperation = (kind: string, request: Record<string, unknown>, onProgress: (update: ClaimAttachProgressDto) => void) => {
    const waitingCheck = { checkWaiting, onProgress };
    if (kind === 'add-web') return api.addLearningWebSource(request as unknown as AddLearningWebSourceRequestDto, waitingCheck).then(unwrap);
    if (kind === 'add-document') return api.addLearningDocumentSource(request as unknown as AddLearningDocumentSourceRequestDto, waitingCheck).then(unwrap);
    if (kind === 'add-text') return api.addLearningTextSource(request as unknown as AddLearningTextSourceRequestDto, waitingCheck).then(unwrap);
    if (kind.startsWith('refresh:')) return api.refreshLearningSource(request as unknown as RefreshLearningSourceRequestDto).then(unwrap);
    if (kind.startsWith('adopt:')) return api.adoptLearningSourceVersion(request as unknown as AdoptLearningSourceVersionRequestDto).then(unwrap);
    return api.updateLearningSourcePolicy(request as unknown as UpdateLearningSourcePolicyRequestDto).then(unwrap);
  };

  useEffect(() => { const timer = window.setTimeout(() => setQuery(searchText.trim()), 220); return () => window.clearTimeout(timer); }, [searchText]);
  useLayoutEffect(() => {
    if (!addOpen) return;
    // A new material type puts focus on its first field.
    dialogRef.current?.querySelector<HTMLElement>('[data-add-focus]')?.focus();
  }, [addOpen, addKind]);
  const sources = useMemo(() => workspace.data?.sources ?? EMPTY_SOURCES, [workspace.data?.sources]);
  const totalVersionCount = useMemo(
    () => sources.reduce((sum, source) => sum + Math.max(1, source.versions.length), 0),
    [sources],
  );
  const search = useSearchLearningSources(query ? { programId, query, limit: Math.max(totalVersionCount, 200) } : null);
  useEffect(() => {
    if (!sources.length) { setSelectedId(''); setSelectedVersionId(''); return; }
    if (!sources.some((item) => item.id === selectedId)) {
      const first = sources[0]; setSelectedId(first.id); setSelectedVersionId(first.activeVersionId ?? first.pendingVersionId ?? '');
    }
  }, [sources, selectedId]);
  const selected = sources.find((source) => source.id === selectedId) ?? null;
  const selectedVersion = selected?.versions.find((item) => item.id === selectedVersionId) ?? null;
  const detailRequest = active && selected && selectedVersionId ? { programId, sourceId: selected.id, versionId: selectedVersionId } : null;
  const detail = useLearningSourceVersion(detailRequest);
  // Levels as the gate reads them, from judgements already made (§19).
  const trust = useSourceTrust(active ? { programId, sourceIds: [], claim: null, includeImpact: false } : null);
  const trustBySource = useMemo(() => new Map((trust.data?.sources ?? []).map((entry) => [entry.sourceId, entry])), [trust.data]);
  const titleOfVersion = (versionId: string) => {
    const owner = sources.find((source) => source.versions.some((version) => version.id === versionId));
    return owner?.versions.find((version) => version.id === versionId)?.title ?? (owner ? sourceTitle(owner) : null);
  };
  const visibleSources = useMemo(() => {
    const haystack = query ? new Set((search.data ?? []).map((result) => result.sourceId)) : null;
    return sources.filter((source) => {
      if (filter === 'updates' && !source.pendingVersionId) return false;
      if (filter === 'pinned' && source.freshnessPolicy !== 'fixed') return false;
      if (filter === 'attention' && source.latestCheck?.status !== 'failed' && !source.pendingVersionId && !isLegacy(source)) return false;
      if (levelFilter !== 'any' && trustBySource.get(source.id)?.trust.level !== levelFilter) return false;
      return !haystack || haystack.has(source.id);
    });
  }, [filter, levelFilter, query, search.data, sources, trustBySource]);
  const listKey = `${filter}\n${levelFilter}\n${query}`;
  if (listPage.key !== listKey) setListPage({ key: listKey, page: 1 });
  const pageCount = Math.max(1, Math.ceil(visibleSources.length / pageSize));
  const page = Math.min(listPage.key === listKey ? listPage.page : 1, pageCount);
  const pageStart = (page - 1) * pageSize;
  const pageSources = visibleSources.slice(pageStart, pageStart + pageSize);
  const goToPage = (next: number) => setListPage({ key: listKey, page: Math.min(Math.max(1, next), pageCount) });
  const changePageSize = (size: number) => {
    writePageSize(size);
    setPageSize(size);
    // Keep the first source on screen in view rather than jumping back to the start.
    setListPage({ key: listKey, page: Math.floor(pageStart / size) + 1 });
  };

  const counts = {
    downloaded: sources.filter((source) => Boolean(source.activeVersionId)).length,
    pinned: sources.filter((source) => source.freshnessPolicy === 'fixed').length,
    updates: sources.filter((source) => Boolean(source.pendingVersionId)).length,
    failed: sources.filter((source) => source.latestCheck?.status === 'failed').length,
    legacy: sources.filter(isLegacy).length,
  };

  const perform = async <T extends Record<string, unknown>>(
    kind: string,
    payload: Omit<T, 'operationId'> | T,
    options: { closeOnSuccess?: boolean } = {},
  ) => {
    const { closeOnSuccess = true } = options;
    const { operationId: providedOperationId, ...requestPayload } = payload as T & { operationId?: string };
    const fingerprint = JSON.stringify(requestPayload);
    const previous = lastItemRef.current;
    const item: RetryOperation = previous?.kind === kind && previous.fingerprint === fingerprint
      ? previous
      : { kind, fingerprint, request: { ...requestPayload, operationId: providedOperationId ?? newId() } };
    lastItemRef.current = item;
    const ok = await runProgramOperation(programId, client, item, (req, onProgress) => executeSourceOperation(kind, req, onProgress));
    if (ok) {
      lastItemRef.current = null;
      if (closeOnSuccess && kind.startsWith('add-')) setAddOpen(false);
    }
    return ok;
  };

  const addRequest = <T extends Record<string, unknown>>(
    kind: string,
    input: Omit<T, 'operationId' | 'sourceId' | 'versionId'>,
  ) => {
    const fingerprint = JSON.stringify(input);
    let operation = preparedAddRef.current;
    if (!operation?.kind || operation.kind !== kind || operation.fingerprint !== fingerprint) {
      operation = { kind, fingerprint, request: { ...input, sourceId: newId(), versionId: newId(), operationId: newId() } };
      preparedAddRef.current = operation;
    }
    return operation.request as T;
  };

  const openSource = (sourceId: string, versionId?: string) => {
    const item = sources.find((entry) => entry.id === sourceId);
    if (!item) return;
    setSelectedId(sourceId);
    setSelectedVersionId(versionId ?? item.activeVersionId ?? item.pendingVersionId ?? '');
    // Opened from a search match: turn the list to the page that holds it.
    const index = visibleSources.findIndex((entry) => entry.id === sourceId);
    if (index >= 0) goToPage(Math.floor(index / pageSize) + 1);
  };

  /** Reads the version the detail pane shows in the docked reader, for itself rather than as a citation. */
  const openInReader = () => {
    const sourceId = selected?.id;
    const versionId = detail.data?.version.id;
    if (!sourceId || !versionId) return;
    void reader.open(readerOwner, [{ sourceId, versionId }], { citing: false });
  };

  const submitAdd = async () => {
    setFormError('');
    if (addKind === 'web') {
      let url: URL;
      try { url = new URL(webUrl.trim()); } catch { setFormError('Enter a complete web address, such as https://example.org/article.'); return; }
      if (!['http:', 'https:'].includes(url.protocol)) { setFormError('Use an http or https web address.'); return; }
      const request = addRequest<AddLearningWebSourceRequestDto>('add-web', { programId, url: url.href, freshnessPolicy: webPolicy });
      const ok = await perform<AddLearningWebSourceRequestDto>('add-web', request);
      if (ok) { preparedAddRef.current = null; setWebUrl(''); setAddOpen(false); }
      return;
    }
    if (addKind === 'document') {
      if (selectedDocuments.length === 0) { setFormError('Choose a document from your Library.'); return; }
      const remaining = [...selectedDocuments];
      while (remaining.length > 0) {
        const current = remaining[0];
        const request = addRequest<AddLearningDocumentSourceRequestDto>('add-document', { programId, documentId: current.id });
        const ok = await perform<AddLearningDocumentSourceRequestDto>('add-document', request, { closeOnSuccess: remaining.length === 1 });
        if (!ok) {
          setSelectedDocuments(remaining);
          return;
        }
        preparedAddRef.current = null;
        remaining.shift();
      }
      setSelectedDocuments([]);
      setAddOpen(false);
      return;
    }
    if (!pasteTitle.trim()) { setFormError('Give this saved text a title.'); return; }
    if (!pasteText.trim()) { setFormError('Paste some text to save.'); return; }
    const request = addRequest<AddLearningTextSourceRequestDto>('add-text', { programId, title: pasteTitle.trim(), publisher: pastePublisher.trim() || null, text: pasteText });
    const ok = await perform<AddLearningTextSourceRequestDto>('add-text', request);
    if (ok) { preparedAddRef.current = null; setPasteTitle(''); setPastePublisher(''); setPasteText(''); setAddOpen(false); }
  };

  const runRefresh = async (source: LearningSourceLibraryItemDto) => {
    const request: Omit<RefreshLearningSourceRequestDto, 'operationId'> = { programId, sourceId: source.id, expectedRevision: source.revision };
    await perform<RefreshLearningSourceRequestDto>(`refresh:${source.id}`, request);
  };
  const runAdopt = async (source: LearningSourceLibraryItemDto) => {
    if (!source.pendingVersionId) return;
    const request: Omit<AdoptLearningSourceVersionRequestDto, 'operationId'> = { programId, sourceId: source.id, versionId: source.pendingVersionId, expectedRevision: source.revision };
    const ok = await perform<AdoptLearningSourceVersionRequestDto>(`adopt:${source.id}`, request);
    if (ok) setSelectedVersionId(source.pendingVersionId);
  };
  const runPolicy = async (source: LearningSourceLibraryItemDto, policy: LearningSourcePolicy) => {
    const request: Omit<UpdateLearningSourcePolicyRequestDto, 'operationId'> = { programId, sourceId: source.id, freshnessPolicy: policy, expectedRevision: source.revision };
    await perform<UpdateLearningSourcePolicyRequestDto>(`policy:${source.id}`, request);
  };

  if (workspace.isLoading) return <div role="status" className="rounded-xl border border-border-subtle bg-surface p-8 text-sm text-text-muted">Opening the source library…</div>;
  if (workspace.error) return <section className="rounded-xl border border-border-subtle bg-surface p-6"><h3 className="font-sans text-lg font-semibold tracking-tight text-text-primary">The source library could not be opened</h3><p role="alert" className="mt-2 text-sm text-danger-fg">{workspace.error.message}</p><button type="button" onClick={() => void workspace.refetch()} className="mt-4 inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3.5 text-xs font-medium text-text-primary transition-colors hover:border-border-strong hover:bg-surface-raised">Retry</button></section>;

  return <div className="min-w-0" data-testid="learning-sources-workspace">
    <header className="mb-4 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface px-4 py-3.5 sm:px-5">
      <div className="min-w-0">
        <div className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1">
          <h2 className="font-sans text-lg font-semibold tracking-tight text-text-primary sm:text-xl">Sources</h2>
          <span className="text-xs tabular-nums text-text-muted">
            {counts.downloaded} downloaded · {counts.pinned} pinned
          </span>
          {counts.updates > 0 && (
            <span className="rounded-full bg-warning-muted px-2 py-0.5 text-xxs font-medium tabular-nums text-warning-fg">
              {counts.updates} update{counts.updates === 1 ? '' : 's'}
            </span>
          )}
          {counts.failed > 0 && (
            <span className="rounded-full bg-danger-muted px-2 py-0.5 text-xxs font-medium tabular-nums text-danger-fg">
              {counts.failed} failed check{counts.failed === 1 ? '' : 's'}
            </span>
          )}
          {counts.legacy > 0 && (
            <span className="rounded-full border border-border-subtle bg-surface-sunken px-2 py-0.5 text-xxs tabular-nums text-text-muted">
              {counts.legacy} bounded capture{counts.legacy === 1 ? '' : 's'}
            </span>
          )}
        </div>
        <p className="mt-1 max-w-2xl text-xs leading-5 text-text-secondary">Reference collection used to write and check your lessons. Saved versions remain available for offline reading.</p>
      </div>
      <button ref={addTriggerRef} type="button" disabled={mutationBusy} onClick={() => { setFormError(''); setDismissed(true); setAddOpen(true); }} className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50"><Plus size={14} /> Add material</button>
    </header>

    {!addOpen && mutationBusy && <p role="status" className="mb-4 rounded-xl border border-border-subtle bg-surface px-4 py-3 text-sm text-text-secondary">{recheckProgress ? progressLine(recheckProgress) : 'Saving source…'}</p>}
    {recheckLine(recheck) && <p role="status" className="mb-4 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-xl border border-border-subtle bg-surface px-4 py-3 text-sm text-text-primary">
      <span>{recheckLine(recheck)}</span>
      {onOpenReview && <button type="button" onClick={onOpenReview} className="font-medium text-accent underline underline-offset-2">Open the review</button>}
    </p>}

    <SourceCleanup programId={programId} notSources={workspace.data?.notSources ?? []} unusedResearch={workspace.data?.unusedResearch ?? []} />

    {(operationMessage || reloadRequired) && <div role="alert" className="mb-4 rounded-xl border border-danger/30 bg-danger-muted p-4 text-sm text-danger-fg"><p>{reloadRequired ? 'This source changed elsewhere. Reload the latest version before trying again.' : operationMessage}</p><div className="mt-3 flex flex-wrap gap-2">{retryOperation && !reloadRequired && <button type="button" onClick={() => void retryProgramOperation(programId, client, (req, onProgress) => executeSourceOperation(retryOperation.kind, req, onProgress))} className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover">Try again</button>}{reloadRequired && <button type="button" onClick={() => { setDismissed(true); void workspace.refetch(); }} className="inline-flex h-8 items-center rounded-lg border border-danger/40 bg-surface px-3.5 text-xs font-medium text-danger-fg hover:bg-surface-raised">Reload sources</button>}</div></div>}

    <div className="grid min-w-0 gap-4 lg:grid-cols-[minmax(230px,0.36fr)_minmax(0,1fr)]">
      <aside className="min-w-0 rounded-xl border border-border-subtle bg-surface p-4">
        <div className="flex flex-wrap items-center justify-between gap-2"><h3 className="font-sans text-sm font-semibold tracking-tight text-text-primary">Library</h3><span className="text-xs tabular-nums text-text-muted">{sources.length} {sources.length === 1 ? 'source' : 'sources'}</span></div>
        <label className="mt-3 flex h-8 items-center gap-2 rounded-lg border border-border-default bg-surface-sunken/50 px-2.5 transition-colors focus-within:border-accent focus-within:ring-2 focus-within:ring-ring"><Search size={14} className="shrink-0 text-text-muted" /><input aria-label="Search saved source text" value={searchText} onChange={(event) => setSearchText(event.target.value)} placeholder="Search saved text" className="min-w-0 flex-1 bg-transparent text-xs text-text-primary outline-hidden placeholder:text-text-muted" /></label>
        {query && <p className="mt-1.5 text-xxs text-text-muted">Searching saved versions only · never opens the web</p>}
        <div className="mt-2.5 space-y-2" aria-label="Source filters">
          <div className="grid grid-cols-4 gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-0.5">
            {([['all', 'All'], ['updates', 'Updates'], ['pinned', 'Pinned'], ['attention', 'Attention']] as const).map(([value, label]) => (
              <button key={value} type="button" aria-pressed={filter === value} onClick={() => setFilter(value)} className={`h-6 truncate rounded-md px-1.5 text-xxs font-medium transition-colors ${filter === value ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-muted hover:text-text-primary'}`}>{label}</button>
            ))}
          </div>
          <label className="flex items-center justify-between gap-2 text-xxs text-text-muted">
            <span>Trust level</span>
            <select aria-label="Filter by trust level" value={levelFilter} onChange={(event) => setLevelFilter(event.target.value as LearningTrustLevel | 'any')} className="h-7 min-w-0 rounded-md border border-border-default bg-surface pl-2 pr-7 text-xxs text-text-primary">
              <option value="any">Any</option>
              {TRUST_LEVELS.map((level) => <option key={level} value={level}>{LEVEL_WORD[level]}</option>)}
            </select>
          </label>
        </div>
        {query && search.isLoading && <p role="status" className="mt-3 text-xs text-text-muted">Searching saved text…</p>}
        {query && search.error && <div className="mt-3 rounded-lg border border-danger/25 bg-danger-muted p-3 text-xs text-danger-fg"><p role="alert">Search failed: {search.error.message}</p><button type="button" onClick={() => void search.refetch()} className="mt-2 underline">Retry search</button></div>}
        {visibleSources.length > SOURCE_PAGE_SIZES[0] && <div className="mt-3 flex flex-wrap items-center justify-between gap-x-2 gap-y-1.5">
          <span role="status" className="text-xxs tabular-nums text-text-muted">{pageStart + 1}–{pageStart + pageSources.length} of {visibleSources.length}</span>
          <nav aria-label="Source pages" className="flex items-center gap-0.5">
            <button type="button" aria-label="First page" title="First page" disabled={page === 1} onClick={() => goToPage(1)} className={PAGER_BUTTON}><ChevronsLeft size={14} /></button>
            <button type="button" aria-label="Previous page" title="Previous page" disabled={page === 1} onClick={() => goToPage(page - 1)} className={PAGER_BUTTON}><ChevronLeft size={14} /></button>
            <button type="button" aria-label="Next page" title="Next page" disabled={page === pageCount} onClick={() => goToPage(page + 1)} className={PAGER_BUTTON}><ChevronRight size={14} /></button>
            <button type="button" aria-label="Last page" title="Last page" disabled={page === pageCount} onClick={() => goToPage(pageCount)} className={PAGER_BUTTON}><ChevronsRight size={14} /></button>
          </nav>
          <label className="ml-auto flex items-center gap-1.5 text-xxs text-text-muted">Show<select aria-label="Sources per page" value={pageSize} onChange={(event) => changePageSize(Number(event.target.value))} className="h-6 rounded-md border border-border-default bg-surface pl-1.5 pr-6 text-xxs text-text-primary">{SOURCE_PAGE_SIZES.map((size) => <option key={size} value={size}>{size}</option>)}</select>per page</label>
        </div>}
        <div className="mt-3 space-y-1" aria-label="Source list">{pageSources.map((source) => {
          const title = sourceTitle(source); const status = statusLabel(source); const active = selectedId === source.id;
          return <button key={source.id} type="button" onClick={() => openSource(source.id)} aria-current={active ? 'true' : undefined} className={`w-full min-w-0 rounded-lg border px-2.5 py-2.5 text-left transition-colors ${active ? 'border-accent/40 bg-accent-muted/35' : 'border-transparent hover:border-border-subtle hover:bg-surface-raised/60'}`}><span className="flex min-w-0 items-center gap-2.5"><span className="grid h-7 w-7 shrink-0 place-items-center rounded-md bg-surface-sunken text-accent">{source.kind === 'web' ? <Globe2 size={14} /> : source.kind === 'document' ? <BookOpen size={14} /> : <FileText size={14} />}</span><span className="min-w-0 flex-1"><span className="block truncate text-[13px] font-medium text-text-primary">{title}</span><span className="mt-0.5 block truncate text-xxs text-text-muted">{status}</span><span className="mt-1 flex flex-wrap gap-1"><span className="inline-block rounded-full border border-border-subtle px-1.5 py-px text-xxs text-text-secondary">{addedByLabel(source.addedBy, source.kind)}</span>{trustBySource.get(source.id) && <TrustLevelChip trust={trustBySource.get(source.id)!.trust} />}</span></span><ChevronRight size={14} className="shrink-0 text-text-muted" /></span></button>;
        })}{!visibleSources.length && <p className="rounded-lg bg-surface-sunken/60 p-3.5 text-xs leading-5 text-text-muted">{sources.length ? query ? 'No saved text matches this search and filter.' : 'No sources match this filter.' : 'No materials have been saved to this program yet.'}</p>}</div>
      </aside>

      <main className="min-w-0 rounded-xl border border-border-subtle bg-surface p-4 sm:p-6">
        {!selected ? <div className="grid min-h-64 place-items-center rounded-xl border border-dashed border-border-default bg-bg p-8 text-center"><div><BookOpen className="mx-auto text-accent" /><h3 className="mt-3 font-sans text-lg font-semibold tracking-tight text-text-primary">A library for this course</h3><p className="mt-2 max-w-sm text-sm leading-6 text-text-muted">Add a web page, a Library document, or your own text to build a source record with readable history.</p><button type="button" onClick={() => setAddOpen(true)} className="mt-4 inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover">Add first material</button></div></div> : <>
          <div className="flex flex-wrap items-start justify-between gap-3"><div className="min-w-0"><div className="flex flex-wrap items-center gap-2 text-xxs font-semibold uppercase tracking-wider text-accent">{selected.kind} <span className="text-text-muted">· {prettyPolicy(selected.freshnessPolicy)}</span><span className="rounded-full border border-border-subtle px-2 py-0.5 normal-case tracking-normal text-text-secondary">{addedByLabel(selected.addedBy, selected.kind)}</span></div>{selected.kind === 'pasted' && selected.addedBy === 'user' && <p className="mt-1 text-xxs text-text-muted">Pasted text has no public provenance; it is checked like any other source.</p>}<h3 className="mt-1 wrap-break-word font-sans text-lg font-semibold tracking-tight text-text-primary sm:text-xl">{selectedVersion?.title ?? sourceTitle(selected)}</h3>{selectedVersion?.publisher && <p className="mt-1 text-xs text-text-secondary">{selectedVersion.publisher}</p>}</div><div className="flex flex-wrap items-center gap-2"><button type="button" disabled={!detail.data} onClick={openInReader} className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-secondary transition-colors hover:border-border-strong hover:text-text-primary disabled:opacity-45"><BookOpen size={13} /> Open in reader</button>{selected.kind === 'web' && <button type="button" disabled={mutationBusy || selected.freshnessPolicy === 'fixed'} onClick={() => void runRefresh(selected)} className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary transition-colors hover:border-border-strong hover:bg-surface-raised disabled:opacity-45"><RefreshCw size={13} /> Check for changes</button>}</div></div>
          {selected.kind === 'web' && <div className="mt-4 flex min-w-0 flex-wrap items-center gap-3 border-t border-border-subtle pt-3.5"><label htmlFor="source-policy" className="w-full text-xs font-medium text-text-secondary sm:w-auto">Freshness policy</label><select id="source-policy" disabled={mutationBusy} value={selected.freshnessPolicy} onChange={(event) => void runPolicy(selected, event.target.value as LearningSourcePolicy)} className="h-8 w-full min-w-0 max-w-full rounded-lg border border-border-default bg-surface pl-3 pr-8 text-xs text-text-primary disabled:opacity-50 sm:w-auto"><option value="fixed">Fixed snapshot · pinned</option><option value="manual">Manual checks</option><option value="before_use">Before use</option></select><span className="min-w-0 flex-1 text-xxs leading-4 text-text-muted">Fixed pins this edition. Manual lets you decide when to check. Before use checks web sources before lesson preparation. A check cannot prove when the publisher last changed a page.</span></div>}
          {selected.pendingVersion && <section aria-label="Available update" className="mt-4 rounded-xl border border-warning/25 bg-warning-muted/35 p-4"><div className="flex flex-wrap items-start justify-between gap-3"><div><div className="text-xxs font-semibold uppercase tracking-wider text-warning-fg">Update available · saved edition stays active</div><p className="mt-1 text-xs leading-5 text-text-secondary">Compare the saved text before choosing whether future lesson preparation should use this version.</p></div><button type="button" disabled={mutationBusy} onClick={() => setSelectedVersionId(selected.pendingVersionId!)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary transition-colors hover:border-border-strong disabled:opacity-50">Review update</button></div><div className="mt-3 grid gap-3 sm:grid-cols-2"><div className="rounded-lg border border-border-subtle bg-surface p-3"><div className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Current edition · v{selected.activeVersion?.versionNumber ?? '—'}</div><p className="mt-2 line-clamp-4 whitespace-pre-wrap text-xs leading-5 text-text-secondary">{selected.activeVersion?.excerpt ?? 'No active version'}</p></div><div className="rounded-lg border border-warning/25 bg-surface p-3"><div className="text-xxs font-semibold uppercase tracking-wider text-warning-fg">New representation · v{selected.pendingVersion.versionNumber}</div><p className="mt-2 line-clamp-4 whitespace-pre-wrap text-xs leading-5 text-text-secondary">{selected.pendingVersion.excerpt}</p></div></div>{selectedVersionId === selected.pendingVersion.id && <button type="button" disabled={mutationBusy} onClick={() => void runAdopt(selected)} className="mt-3 inline-flex h-8 items-center gap-2 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:opacity-50"><Check size={14} /> Adopt this version</button>}</section>}
          {selected.latestCheck && <p className={`mt-3 flex items-start gap-2 rounded-lg px-3 py-2 text-xs leading-5 ${selected.latestCheck.status === 'failed' ? 'border border-danger/25 bg-danger-muted text-danger-fg' : 'bg-surface-sunken/70 text-text-muted'}`}><Clock3 size={14} className="mt-0.5 shrink-0" /><span>{selected.latestCheck.status === 'failed' ? `Last check failed · ${selected.latestCheck.message ?? 'The saved version was kept.'}` : selected.latestCheck.status === 'update_available' ? selected.pendingVersionId ? 'A newer representation is waiting for your review.' : 'A changed representation was adopted; this is the result of that earlier check.' : 'Last check found the same saved text.'} Checked {date(selected.latestCheck.checkedAt)}. This is an acquisition time, not a publisher update time.</span>{selected.latestCheck.status === 'failed' && selected.kind === 'web' && <button type="button" disabled={mutationBusy} onClick={() => void runRefresh(selected)} className="shrink-0 underline disabled:opacity-50">Retry</button>}</p>}
          {isLegacy(selected) && <p className="mt-3 flex gap-2 rounded-lg border border-warning/25 bg-warning-muted/35 p-3 text-xs leading-5 text-warning-fg"><ShieldAlert size={14} className="mt-0.5 shrink-0" />This source began as a legacy bounded excerpt. The original complete text was not preserved, so this record may be truncated.</p>}
          <div className="mt-5 flex flex-wrap items-center justify-between gap-3 border-t border-border-subtle pt-4"><div><div className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Saved edition</div><div className="mt-0.5 text-xs text-text-secondary">{selectedVersion ? `Version ${selectedVersion.versionNumber} · captured ${date(selectedVersion.acquiredAt)}` : 'Choose a saved version'}</div></div><label className="flex items-center gap-2 text-xs text-text-muted">Version history<select aria-label="Source version history" value={selectedVersionId} onChange={(event) => setSelectedVersionId(event.target.value)} className="h-8 max-w-[220px] rounded-lg border border-border-default bg-surface pl-2.5 pr-8 text-xs text-text-primary">{selected.versions.map((version) => <option key={version.id} value={version.id}>v{version.versionNumber} · {version.title}</option>)}</select></label></div>
          {detail.isLoading ? <p role="status" className="py-8 text-sm text-text-muted">Opening saved version…</p> : detail.error ? <div className="py-8"><p role="alert" className="text-sm text-danger-fg">This saved version could not be opened: {detail.error.message}</p><button type="button" onClick={() => void detail.refetch()} className="mt-3 text-xs text-accent underline">Retry</button></div> : detail.data ? <>
            {detail.data.version.truncated && <p className="mt-4 rounded-lg border border-warning/25 bg-warning-muted/35 p-3 text-xs text-warning-fg">This saved text is bounded and may omit material after the captured limit.</p>}
            <SavedSourcePreview
              key={detail.data.version.id}
              fullText={detail.data.fullText}
              extractionVersion={detail.data.version.extractionVersion}
              wordCount={detail.data.version.wordCount}
            />
            <div className="mt-5 grid gap-5 border-t border-border-subtle pt-4 sm:grid-cols-2"><section><h4 className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Provenance</h4><dl className="mt-2 space-y-1.5 text-xs text-text-secondary"><div><dt className="inline text-text-muted">Requested: </dt><dd className="inline break-all">{selected.requestedUrl ?? selected.origin}</dd></div><div><dt className="inline text-text-muted">Resolved: </dt><dd className="inline break-all">{detail.data.version.resolvedUrl ?? 'Not applicable'}</dd></div><div><dt className="inline text-text-muted">Captured: </dt><dd className="inline">{date(detail.data.version.acquiredAt)}</dd></div><div><dt className="inline text-text-muted">Words: </dt><dd className="inline">{detail.data.version.wordCount.toLocaleString()}</dd></div><div><dt className="inline text-text-muted">SHA-256: </dt><dd className="inline break-all font-mono text-xxs">{detail.data.version.contentSha256}</dd></div><div><dt className="inline text-text-muted">Extractor: </dt><dd className="inline">{detail.data.version.extractionVersion}</dd></div></dl></section><section><h4 className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Used in this program</h4>{detail.data.usage.length ? <ul className="mt-2 space-y-2">{detail.data.usage.map((usage, index) => <li key={`${usage.lessonId}-${usage.referenceKind}-${index}`} className="border-l-2 border-accent/40 pl-3"><p className="text-xs font-medium text-text-primary">{usage.lessonTitle}</p><p className="mt-0.5 text-xxs text-text-muted">{usage.referenceKind}: {usage.referenceTitle}</p></li>)}</ul> : <p className="mt-2 text-xs leading-5 text-text-muted">No current lesson or assessment references this version.</p>}</section></div>
            <div className="mt-4 border-t border-border-subtle pt-4"><SourceTrustSection programId={programId} sourceId={selected.id} sourceTitle={sourceTitle(selected)} titleOf={titleOfVersion} /></div>
          </> : <p className="py-8 text-sm text-text-muted">Select a version to read.</p>}
        </>}
      </main>
    </div>

    {query && search.data?.length ? <section className="mt-4 rounded-xl border border-border-subtle bg-surface p-4 sm:p-5"><h3 className="text-xs font-semibold uppercase tracking-wider text-text-muted">Matches in saved text</h3><div className="mt-3 grid gap-2 md:grid-cols-2">{search.data.map((result) => <button type="button" key={`${result.sourceId}-${result.versionId}`} onClick={() => openSource(result.sourceId, result.versionId)} className="rounded-xl border border-border-subtle bg-bg p-3 text-left transition-colors hover:border-border-strong"><span className="block text-xs font-medium text-text-primary">{result.title}</span><span className="mt-1 line-clamp-3 block whitespace-pre-wrap text-xs leading-5 text-text-secondary">{result.excerpt}</span></button>)}</div></section> : null}

    <Dialog open={addOpen} onOpenChange={(open) => { if (!open) setAddOpen(false); }}><DialogContent ref={dialogRef} unstyled hideClose aria-describedby={undefined} tabIndex={-1} overlayClassName="fixed inset-0 z-50 bg-overlay" className="fixed bottom-0 left-1/2 z-50 max-h-[92dvh] w-full max-w-2xl overflow-auto rounded-t-xl border border-border-subtle bg-surface-overlay p-5 shadow-lg [translate:-50%_0] sm:bottom-auto sm:top-1/2 sm:w-[calc(100%-32px)] sm:rounded-2xl sm:p-6 sm:[translate:-50%_-50%]" onOpenAutoFocus={(event) => { event.preventDefault(); dialogRef.current?.querySelector<HTMLElement>('[data-add-focus]')?.focus(); }} onCloseAutoFocus={(event) => { event.preventDefault(); addTriggerRef.current?.focus(); }} onEscapeKeyDown={(event) => { if (mutationBusy) event.preventDefault(); }} onPointerDownOutside={(event) => { if (mutationBusy) event.preventDefault(); }}><div className="flex items-start justify-between gap-4"><div><div className="text-xxs font-semibold uppercase tracking-wider text-accent">Add to this program</div><DialogTitle asChild><h3 className="mt-1 font-sans text-lg font-semibold tracking-tight text-text-primary">Bring in a source</h3></DialogTitle><p className="mt-1.5 text-xs leading-5 text-text-muted">Sources are saved as immutable versions. Reading and search use the captured text.</p></div><button type="button" aria-label="Close add material" disabled={mutationBusy} onClick={() => setAddOpen(false)} className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary disabled:opacity-50"><X size={16} /></button></div>
      <div className="mt-4 grid grid-cols-3 gap-1 rounded-lg border border-border-subtle bg-surface-sunken p-1" role="group" aria-label="Material type">{([['web', 'Web page'], ['document', 'Library document'], ['paste', 'Paste text']] as const).map(([kind, label]) => <button key={kind} type="button" disabled={mutationBusy} aria-pressed={addKind === kind} onClick={() => { setAddKind(kind); setFormError(''); }} className={`h-8 rounded-md px-2 text-xs font-medium transition-colors disabled:opacity-50 ${addKind === kind ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-muted hover:text-text-primary'}`}>{label}</button>)}</div>
      {addKind === 'web' && <div className="mt-4 space-y-3.5"><p className="rounded-lg bg-surface-sunken/70 p-3 text-xs leading-5 text-text-secondary">Lattice captures readable page text for this program. The reader never fetches the page in your browser; you can open the canonical reference separately.</p><label className="block text-xs font-medium text-text-secondary" htmlFor="source-url">Web address<input id="source-url" data-add-focus type="url" value={webUrl} onChange={(event) => setWebUrl(event.target.value)} placeholder="https://example.org/article" className="mt-1.5 h-9 w-full rounded-lg border border-border-default bg-surface px-3 text-sm text-text-primary" /></label><label className="block text-xs font-medium text-text-secondary" htmlFor="new-source-policy">Freshness policy<select id="new-source-policy" value={webPolicy} onChange={(event) => setWebPolicy(event.target.value as LearningSourcePolicy)} className="mt-1.5 h-9 w-full min-w-0 max-w-full rounded-lg border border-border-default bg-surface pl-3 pr-8 text-sm text-text-primary"><option value="fixed">Fixed snapshot · intentionally pinned</option><option value="manual">Manual · I decide when to check</option><option value="before_use">Before use · check before lesson preparation</option></select></label></div>}
      {addKind === 'document' && <div className="mt-4 space-y-3"><p className="rounded-lg bg-surface-sunken/70 p-3 text-xs leading-5 text-text-secondary">Choose indexed documents from a Space. Studio saves a snapshot for this course; later changes to the document do not rewrite it.</p><LearningDocumentPicker selected={selectedDocuments} onChange={setSelectedDocuments} /></div>}
      {addKind === 'paste' && <div className="mt-4 space-y-3"><p className="rounded-lg bg-surface-sunken/70 p-3 text-xs leading-5 text-text-secondary">Paste notes, excerpts, or other material you have permission to use. The complete text is saved as a fixed snapshot and searched in passages when preparing lessons.</p><label className="block text-xs font-medium text-text-secondary" htmlFor="paste-source-title">Title<input id="paste-source-title" data-add-focus value={pasteTitle} onChange={(event) => setPasteTitle(event.target.value)} className="mt-1.5 h-9 w-full rounded-lg border border-border-default bg-surface px-3 text-sm text-text-primary" /></label><label className="block text-xs font-medium text-text-secondary" htmlFor="paste-source-publisher">Publisher or origin <span className="font-normal text-text-muted">(optional)</span><input id="paste-source-publisher" value={pastePublisher} onChange={(event) => setPastePublisher(event.target.value)} className="mt-1.5 h-9 w-full rounded-lg border border-border-default bg-surface px-3 text-sm text-text-primary" /></label><label className="block text-xs font-medium text-text-secondary" htmlFor="paste-source-text">Saved text<textarea id="paste-source-text" value={pasteText} onChange={(event) => setPasteText(event.target.value)} rows={8} className="mt-1.5 w-full resize-y rounded-lg border border-border-default bg-surface px-3 py-2.5 text-sm leading-6 text-text-primary" /></label><div className="text-right text-xxs tabular-nums text-text-muted">{Array.from(pasteText).length.toLocaleString()} characters</div></div>}
      {formError && <p role="alert" className="mt-3 rounded-lg border border-danger/25 bg-danger-muted p-3 text-xs text-danger-fg">{formError}</p>}{operationMessage && retryOperation?.kind.startsWith('add-') && <p role="alert" className="mt-3 text-xs text-danger-fg">{operationMessage} You can retry the same submission without creating a duplicate.</p>}
      <label className="mt-4 flex items-center gap-2 text-xs text-text-secondary"><input type="checkbox" checked={checkWaiting} disabled={mutationBusy} onChange={(event) => setCheckWaiting(event.target.checked)} className="h-3.5 w-3.5 accent-accent" />Check the waiting statements against it</label>
      {mutationBusy && recheckProgress && <p role="status" className="mt-3 truncate text-xs text-text-secondary" title={progressLine(recheckProgress)}>{progressLine(recheckProgress)}</p>}
      <div className="mt-5 flex flex-wrap justify-end gap-2 border-t border-border-subtle pt-4"><button type="button" disabled={mutationBusy} onClick={() => setAddOpen(false)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-strong hover:text-text-primary disabled:opacity-50">Cancel</button><button type="button" disabled={mutationBusy} onClick={() => void submitAdd()} className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50"><Upload size={13} />{mutationBusy ? 'Saving…' : retryOperation?.kind.startsWith('add-') ? 'Try again' : 'Save source'}</button></div>
    </DialogContent></Dialog>

  </div>;
}
