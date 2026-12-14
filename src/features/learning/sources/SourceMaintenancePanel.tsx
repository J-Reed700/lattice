import { useEffect, useMemo, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { AlertTriangle, BookmarkPlus, BookOpenText, LoaderCircle, RotateCcw, Search, Trash2, Undo2 } from 'lucide-react';


import { learningCourseIndexStatusKey } from '@/features/learning/api/learningQueryKeys';
import {
  useCreateLearningSourceSelector,
  useDeleteLearningSourceV2,
  useReimportLearningSource,
  useSearchLearningSourcesSemantically,
} from '@/features/learning/portability/useLearningPortability';
import { useRetry } from '@/features/learning/practice/shared/useRetry';
import { useCourseIndexStatus } from '@/features/learning/sources/useCourseIndexStatus';
import { useLearningSourceVersion, useLearningSourceWorkspace } from '@/features/learning/sources/useLearningSources';
import { newId } from '@/lib/api';
import type { LearningSourceLibraryItemDto } from '@/lib/bindings';
import { utf16ToByte } from '@/shared/edits/offsets';

function sourceName(source: LearningSourceLibraryItemDto) {
  return source.activeVersion?.title ?? source.pendingVersion?.title ?? source.requestedUrl ?? source.versions[0]?.title ?? 'Saved source';
}

const SEMANTIC_SEARCH_STEP = 20;

export function SourceMaintenancePanel({ programId }: { programId: string }) {
  return <SourceMaintenancePanelContent key={programId} programId={programId} />;
}

function SourceMaintenancePanelContent({ programId }: { programId: string }) {
  const workspace = useLearningSourceWorkspace(programId);
  const [selectedId, setSelectedId] = useState('');
  const [versionId, setVersionId] = useState('');
  const [searchDraft, setSearchDraft] = useState('');
  const [searchText, setSearchText] = useState('');
  const [semanticLimit, setSemanticLimit] = useState(SEMANTIC_SEARCH_STEP);
  const [deleteReason, setDeleteReason] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [statusMessage, setStatusMessage] = useState('');
  const [lastAction, setLastAction] = useState<'delete' | 'reimport' | 'selector' | null>(null);
  const [selection, setSelection] = useState<{ start: number; end: number } | null>(null);
  const retry = useRef<Record<string, { key: string; request: Record<string, unknown> }>>({});
  const selected = workspace.data?.sources.find((source) => source.id === selectedId) ?? null;
  const sourceRequest = selected && versionId ? { programId, sourceId: selected.id, versionId } : null;
  const version = useLearningSourceVersion(sourceRequest);
  const semantic = useSearchLearningSourcesSemantically(searchText.trim() ? { programId, query: searchText.trim(), limit: semanticLimit } : null);
  // A search first adds the references new to the course's index to its word
  // index, seconds for a course of hundreds: it says so while it waits, and
  // the course's status is read again once it has.
  const indexStatus = useCourseIndexStatus(programId);
  const newToIndex = indexStatus?.state === 'indexing' ? indexStatus.referencesNew : 0;
  const client = useQueryClient();
  useEffect(() => {
    if (semantic.dataUpdatedAt) void client.invalidateQueries({ queryKey: learningCourseIndexStatusKey(programId), exact: true });
  }, [client, programId, semantic.dataUpdatedAt]);
  const selectors = useCreateLearningSourceSelector();
  const remove = useDeleteLearningSourceV2(programId);
  const restore = useReimportLearningSource(programId);
  const versions = useMemo(() => selected?.versions ?? [], [selected?.versions]);
  const sources = useMemo(() => workspace.data?.sources ?? [], [workspace.data?.sources]);
  useEffect(() => {
    if (!sources.length || sources.some((source) => source.id === selectedId)) return;
    const first = sources[0];
    setSelectedId(first.id);
    setVersionId(first.activeVersionId ?? first.pendingVersionId ?? first.versions[0]?.id ?? '');
  }, [sources, selectedId]);

  const chooseSource = (source: LearningSourceLibraryItemDto) => {
    setSelectedId(source.id);
    setVersionId(source.activeVersionId ?? source.pendingVersionId ?? source.versions[0]?.id ?? '');
    setSelection(null); setConfirmDelete(false); setDeleteReason(''); setStatusMessage(''); setLastAction(null);
  };
  const setRetry = (kind: string, payload: Record<string, unknown>, identity: string) => {
    const key = JSON.stringify(payload);
    const current = retry.current[kind];
    if (current?.key === key) return current.request;
    const request = { ...payload, operationId: identity };
    retry.current[kind] = { key, request };
    return request;
  };

  const removeRun = useRetry(async (request: Record<string, unknown>, name: string) => {
    await remove.mutateAsync(request as never);
    setStatusMessage(`“${name}” was removed from active program materials. Its historical source record remains available.`);
    setConfirmDelete(false); setDeleteReason('');
  });
  const restoreRun = useRetry(async (request: Record<string, unknown>, number: number | string) => {
    await restore.mutateAsync(request as never);
    setStatusMessage(`Version ${number} was restored as the active source version.`);
  });
  const selectorRun = useRetry(async (entry: { request: Record<string, unknown> }) => {
    const saved = await selectors.mutateAsync(entry.request as never);
    delete retry.current.selector;
    setSelection(null);
    setStatusMessage(`Quote saved · ${saved.matchStatus.replace(/_/g, ' ')} match`);
  });
  const failed = lastAction === 'delete' ? removeRun : lastAction === 'reimport' ? restoreRun : lastAction === 'selector' ? selectorRun : null;
  const error = failed?.error ?? '';
  const reloadRequired = Boolean(failed?.conflict);

  const doDelete = () => {
    if (!selected || !deleteReason.trim()) return;
    const payload = { programId, sourceId: selected.id, expectedRevision: selected.revision, reason: deleteReason.trim() };
    const request = setRetry(`delete:${selected.id}`, payload, newId());
    setStatusMessage(''); setLastAction('delete');
    void removeRun.run(request, sourceName(selected));
  };

  const doReimport = () => {
    if (!selected || !versionId) return;
    const payload = { programId, sourceId: selected.id, versionId, expectedRevision: selected.revision, replacementText: null };
    const request = setRetry(`reimport:${selected.id}`, payload, newId());
    setStatusMessage(''); setLastAction('reimport');
    void restoreRun.run(request, versions.find((item) => item.id === versionId)?.versionNumber ?? '');
  };

  const saveSelector = () => {
    if (!selected || !version.data?.fullText || !selection || selection.start >= selection.end) return;
    const fullText = version.data.fullText;
    const startByte = utf16ToByte(fullText, selection.start);
    const endByte = utf16ToByte(fullText, selection.end);
    const payload = { programId, sourceId: selected.id, sourceVersionId: versionId, startByte, endByte };
    const key = JSON.stringify(payload);
    let entry = retry.current.selector;
    if (entry?.key !== key) entry = { key, request: { ...payload, selectorId: newId(), operationId: newId() } };
    retry.current.selector = entry;
    setStatusMessage(''); setLastAction('selector');
    void selectorRun.run(entry);
  };

  if (workspace.isLoading) return <div role="status" className="rounded-xl border border-border-subtle bg-bg p-4 text-xs text-text-muted">Loading source history…</div>;
  if (workspace.error) return <div className="rounded-xl border border-danger/30 bg-danger-muted p-4"><p role="alert" className="text-xs text-danger-fg">{workspace.error.message}</p><button type="button" onClick={() => void workspace.refetch()} className="mt-2 text-xs text-danger-fg underline">Retry</button></div>;
  const activeSources = sources.filter((source) => !source.deletedAt);
  const tombstones = sources.filter((source) => Boolean(source.deletedAt));

  return <section className="min-w-0 rounded-xl border border-border-subtle bg-surface p-4 sm:p-6" data-testid="source-maintenance"><header><p className="text-xxs font-semibold uppercase tracking-wider text-accent">Source continuity</p><h3 className="mt-1 font-sans text-lg font-semibold tracking-tight text-text-primary sm:text-xl">Reconnect quotes and saved versions</h3><p className="mt-1.5 max-w-3xl text-xs leading-5 text-text-secondary">Find related passages in this program’s stored source versions, preserve exact quote selectors, and restore a version or remove a source with its history retained.</p></header>
    {statusMessage && <p role="status" className="mt-4 rounded-lg border border-success/25 bg-success-muted p-3 text-xs leading-5 text-success-fg">{statusMessage}</p>}{error && <div role="alert" className="mt-4 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-danger/25 bg-danger-muted p-3 text-xs text-danger-fg"><span>{error}</span>{reloadRequired ? <button type="button" disabled={workspace.isFetching} onClick={() => { void workspace.refetch(); setLastAction(null); }} className="inline-flex items-center gap-1 underline"><RotateCcw size={12} aria-hidden="true" />Reload source workspace</button> : failed && <button type="button" disabled={selectors.isPending || remove.isPending || restore.isPending} onClick={failed.retry} className="inline-flex items-center gap-1 underline"><RotateCcw size={12} aria-hidden="true" />Try again</button>}</div>}
    <div className="mt-4 grid min-w-0 gap-4 xl:grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)]">
      <div className="min-w-0 space-y-4">
        <form onSubmit={(event) => { event.preventDefault(); setSemanticLimit(SEMANTIC_SEARCH_STEP); setSearchText(searchDraft); }} className="rounded-xl border border-border-subtle bg-bg p-3.5"><label className="text-xs font-medium text-text-primary" htmlFor="semantic-source-search">Search related saved material</label><div className="mt-2 flex min-w-0 gap-2"><input id="semantic-source-search" value={searchDraft} onChange={(event) => setSearchDraft(event.target.value)} placeholder="A concept, process, or question" className="h-8 min-w-0 flex-1 rounded-lg border border-border-default bg-surface px-3 text-xs text-text-primary" /><button type="submit" disabled={!searchDraft.trim() || semantic.isFetching} aria-label="Search program source versions" className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-action text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-40"><Search size={14} /></button></div><p className="mt-2 text-xxs leading-4 text-text-muted">Search reads only text saved in this program; each result identifies whether retrieval used hybrid search or a keyword fallback. It never fetches source URLs.</p>
          {semantic.isFetching && <p role="status" className="mt-2 text-xxs text-text-muted"><LoaderCircle size={12} className="mr-1 inline animate-spin" />{newToIndex > 0 ? `Adding ${newToIndex.toLocaleString()} new ${newToIndex === 1 ? 'reference' : 'references'} to the course’s word index, then searching…` : 'Searching saved versions…'}</p>}{semantic.error && <div className="mt-2 flex items-center justify-between gap-2 text-xxs text-danger-fg"><span>{semantic.error.message}</span><button type="button" onClick={() => void semantic.refetch()} className="underline">Retry</button></div>}{semantic.data && <ol className="mt-3 max-h-64 space-y-2 overflow-auto">{semantic.data.map((result, index) => <li key={`${result.sourceId}:${result.version.id}:${index}`} className="rounded-lg border border-border-subtle bg-surface p-3"><p className="text-xs font-medium text-text-primary">{result.version.title}</p><blockquote className="mt-1 border-l-2 border-accent/40 pl-2 text-xxs leading-4 text-text-secondary">{result.excerpt}</blockquote><div className="mt-2 flex flex-wrap items-center justify-between gap-2"><span className="text-xxs text-text-muted">{result.retrievalKind.replace(/_/g, ' ')} · Result {index + 1}</span><button type="button" onClick={() => { const source = sources.find((item) => item.id === result.sourceId); if (source) { setSelectedId(source.id); setVersionId(result.version.id); setSelection(null); } }} className="text-xxs font-medium text-accent underline">Open this exact version</button></div></li>)}</ol>}{(semantic.data?.length ?? 0) >= semanticLimit || (semantic.isFetching && semanticLimit > SEMANTIC_SEARCH_STEP && (semantic.data?.length ?? 0) >= semanticLimit - SEMANTIC_SEARCH_STEP) ? <button type="button" disabled={semantic.isFetching} onClick={() => setSemanticLimit((prev) => prev + SEMANTIC_SEARCH_STEP)} className="mt-2 text-xs font-medium text-accent hover:underline disabled:opacity-50">{semantic.isFetching ? 'Loading…' : 'Show more'}</button> : null}{semantic.data?.length === 0 && <p className="mt-3 text-xs text-text-muted">No matching saved passages.</p>}</form>
        <section className="rounded-xl border border-border-subtle bg-bg p-3.5"><div className="flex items-center justify-between gap-2"><h4 className="text-xs font-semibold text-text-primary">Program sources</h4><span className="text-xxs tabular-nums text-text-muted">{activeSources.length} active · {tombstones.length} removed</span></div>{sources.length ? <div className="mt-2 max-h-72 space-y-1 overflow-auto">{sources.map((source) => <button type="button" key={source.id} aria-pressed={selected?.id === source.id} onClick={() => chooseSource(source)} className={`flex w-full min-w-0 items-start gap-2 rounded-lg px-3 py-2 text-left transition-colors ${selected?.id === source.id ? 'bg-accent-muted text-accent' : 'hover:bg-surface'}`}><BookOpenText size={14} className="mt-0.5 shrink-0" /><span className="min-w-0 flex-1"><span className="block truncate text-xs font-medium">{sourceName(source)}</span><span className="mt-0.5 block text-xxs text-text-muted">{source.deletedAt ? `Removed · ${new Date(source.deletedAt).toLocaleDateString()}` : 'Active in source library'} · {source.versions.length} saved version{source.versions.length === 1 ? '' : 's'}</span></span></button>)}</div> : <p className="mt-3 rounded-lg border border-dashed border-border-default p-4 text-xs text-text-muted">Add a saved material in Sources before creating quote selectors or searching this program.</p>}</section>
      </div>

      <section className="min-w-0 rounded-xl border border-border-subtle bg-bg p-3.5 sm:p-4">{!selected ? <div className="grid min-h-48 place-items-center rounded-lg border border-dashed border-border-default p-5 text-center"><div><BookOpenText size={20} className="mx-auto text-text-muted" /><p className="mt-2 text-xs text-text-muted">Choose a source to review its immutable versions.</p></div></div> : <><div className="flex min-w-0 flex-wrap items-start justify-between gap-3"><div className="min-w-0"><span className={`rounded-full px-2.5 py-0.5 text-xxs font-medium ${selected.deletedAt ? 'bg-warning-muted text-warning-fg' : 'bg-success-muted text-success-fg'}`}>{selected.deletedAt ? 'Historical tombstone' : 'Active source'}</span><h4 className="mt-2 wrap-break-word font-sans text-base font-semibold tracking-tight text-text-primary">{sourceName(selected)}</h4>{selected.deletedAt && <p className="mt-1 wrap-break-word text-xxs text-text-muted">Removed {new Date(selected.deletedAt).toLocaleString()}{selected.deletionReason ? ` · ${selected.deletionReason}` : ''}</p>}</div><label className="min-w-0 max-w-full text-xxs font-medium text-text-muted">Saved version<select value={versionId} onChange={(event) => { setVersionId(event.target.value); setSelection(null); }} className="mt-1 block h-8 w-full min-w-0 max-w-full rounded-lg border border-border-default bg-surface pl-2.5 pr-8 text-xs text-text-primary">{versions.map((item) => <option key={item.id} value={item.id}>v{item.versionNumber} · {item.title}</option>)}</select></label></div>
        {version.isLoading && <p role="status" className="mt-3 text-xs text-text-muted">Loading the exact saved version…</p>}{version.error && <div className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-danger/25 bg-danger-muted p-3 text-xs text-danger-fg"><span>{version.error.message}</span><button type="button" onClick={() => void version.refetch()} className="underline">Retry</button></div>}{version.data && <><div className="mt-3 grid gap-2 sm:grid-cols-3"><div className="rounded-lg border border-border-subtle bg-surface p-2.5"><span className="block text-xxs text-text-muted">Acquired</span><span className="mt-1 block wrap-break-word text-xs text-text-secondary">{new Date(version.data.version.acquiredAt).toLocaleString()}</span></div><div className="rounded-lg border border-border-subtle bg-surface p-2.5"><span className="block text-xxs text-text-muted">Content checksum</span><code className="mt-1 block break-all font-mono text-xxs text-text-secondary">{version.data.version.contentSha256}</code></div><div className="rounded-lg border border-border-subtle bg-surface p-2.5"><span className="block text-xxs text-text-muted">Usage references</span><span className="mt-1 block text-xs tabular-nums text-text-secondary">{version.data.usage.length}</span></div></div>
          <div className="mt-3 rounded-lg border border-border-subtle bg-surface p-3"><div className="flex flex-wrap items-center justify-between gap-2"><h5 className="text-xs font-semibold text-text-primary">Exact saved text</h5><span className="text-xxs text-text-muted">{version.data.version.wordCount} words · {version.data.version.truncated ? 'bounded extraction' : 'full stored text'}</span></div><p className="mt-1 text-xxs text-text-muted">Select a short passage to save an exact quote with surrounding context.</p><textarea aria-label={`Saved source text for ${version.data.version.title}`} readOnly value={version.data.fullText} onSelect={(event) => { const target = event.currentTarget; setSelection({ start: target.selectionStart, end: target.selectionEnd }); }} className="mt-2 block h-64 w-full resize-y whitespace-pre-wrap rounded-lg border border-border-subtle bg-bg p-3 font-sans text-xs leading-5 text-text-secondary sm:h-80" />{selection && <div className="mt-2 flex flex-wrap items-center justify-between gap-2"><span className="min-w-0 wrap-break-word text-xxs text-text-muted">“{version.data.fullText.slice(selection.start, selection.end).slice(0, 100)}{version.data.fullText.slice(selection.start, selection.end).length > 100 ? '…' : ''}”</span><button type="button" disabled={selectors.isPending} onClick={() => void saveSelector()} className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg bg-action px-3 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50"><BookmarkPlus size={12} />{selectors.isPending ? 'Saving quote…' : 'Save exact quote'}</button></div>}</div>
          {version.data.usage.length > 0 && <div className="mt-3"><h5 className="text-xs font-semibold text-text-primary">Cited by</h5><ul className="mt-2 flex flex-wrap gap-2">{version.data.usage.map((usage, index) => <li key={`${usage.lessonId}:${usage.referenceTitle}:${index}`} className="rounded-full border border-border-subtle bg-surface px-2.5 py-1 text-xxs text-text-secondary">{usage.lessonTitle} · {usage.referenceTitle}</li>)}</ul></div>}</>}
        <div className="mt-4 flex flex-wrap gap-2 border-t border-border-subtle pt-4">{selected.deletedAt ? <button type="button" disabled={restore.isPending || !versionId} onClick={() => void doReimport()} className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50"><Undo2 size={12} />{restore.isPending ? 'Restoring…' : 'Re-import selected version'}</button> : <button type="button" disabled={remove.isPending} onClick={() => setConfirmDelete((value) => !value)} className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-danger/30 bg-danger-muted/60 px-3 text-xs font-medium text-danger-fg transition-colors hover:bg-danger-muted disabled:opacity-50"><Trash2 size={12} />Remove source</button>}</div>
        {confirmDelete && <div className="mt-3 rounded-lg border border-danger/30 bg-danger-muted/45 p-3"><p className="flex items-center gap-1.5 text-xs font-medium text-text-primary"><AlertTriangle size={13} className="text-danger-fg" />Remove from active materials?</p><p className="mt-1 text-xxs leading-4 text-text-secondary">Historical citations and source versions remain. This action creates a tombstone; you can re-import a saved version later.</p><label className="mt-3 block text-xxs font-medium text-text-secondary">Reason for removal<textarea value={deleteReason} onChange={(event) => setDeleteReason(event.target.value)} rows={2} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs text-text-primary" /></label><div className="mt-3 flex flex-wrap gap-2"><button type="button" disabled={remove.isPending || !deleteReason.trim()} onClick={() => void doDelete()} className="inline-flex h-8 items-center rounded-lg border border-danger/35 bg-danger-muted px-3 text-xs font-medium text-danger-fg transition-colors hover:bg-danger-muted/80 disabled:opacity-50">{remove.isPending ? 'Removing…' : 'Confirm removal'}</button><button type="button" disabled={remove.isPending} onClick={() => setConfirmDelete(false)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-secondary transition-colors hover:border-border-strong hover:text-text-primary">Keep source</button></div></div>}
      </>}</section>
    </div>
  </section>;
}
