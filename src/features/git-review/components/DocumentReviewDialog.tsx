import { useMemo, useState, type FormEvent } from 'react';

import { BookOpen, FileText, FolderOpen, Search, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { cn } from '@/lib/utils';
import type { DocumentMetadata } from '@/types';

import { LensPicker } from './LensPicker';
import { useLibraryDocuments } from '../api/lenses';
import { useCreateReview } from '../api/queries';
import {
  DEFAULT_REVIEW_LENS,
  type DocumentSourceDto,
  type DomainComparisonSpecDto,
  type ReviewLensDto,
} from '../api/reviewTypes';
import { useFilePickers } from '../hooks/useFilePickers';
import { documentSourceLabel } from '../model/comparison';
import { reviewPath } from '../model/paths';

type DocumentMode = 'single' | 'compare';
type SourceOrigin = 'disk' | 'library';

const DOCUMENT_MODES: ReadonlyArray<{ id: DocumentMode; label: string }> = [
  { id: 'single', label: 'Single document' },
  { id: 'compare', label: 'Compare two versions' },
];

const sameSource = (a: DocumentSourceDto | null, b: DocumentSourceDto | null): boolean => {
  if (!a || !b) return false;
  if (a.kind !== b.kind) return false;
  return a.kind === 'file' && b.kind === 'file'
    ? a.path.trim() === b.path.trim()
    : a.kind === 'library' && b.kind === 'library'
      ? a.documentId === b.documentId
      : false;
};

interface DocumentSourceFieldProps {
  label: string;
  value: DocumentSourceDto | null;
  onChange: (next: DocumentSourceDto | null) => void;
  onPickDiskFile: () => Promise<void>;
  picking: boolean;
  disabled: boolean;
  libraryDocs: readonly DocumentMetadata[];
  libraryLoading: boolean;
  onRequestLibrary: () => void;
}

function DocumentSourceField({
  label,
  value,
  onChange,
  onPickDiskFile,
  picking,
  disabled,
  libraryDocs,
  libraryLoading,
  onRequestLibrary,
}: DocumentSourceFieldProps) {
  const [origin, setOrigin] = useState<SourceOrigin>('disk');
  const [query, setQuery] = useState('');

  const filteredDocs = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (q === '') return libraryDocs;
    return libraryDocs.filter(
      (doc) => doc.fileName.toLowerCase().includes(q) || doc.filePath.toLowerCase().includes(q),
    );
  }, [libraryDocs, query]);

  return (
    <div className="space-y-2 rounded-lg border border-border-subtle bg-surface-sunken/40 p-3">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-text-secondary">{label}</span>
        <div className="inline-flex items-center rounded-md border border-border-subtle bg-surface p-0.5 text-xs">
          <button
            type="button"
            disabled={disabled}
            onClick={() => setOrigin('disk')}
            className={cn(
              'rounded-sm px-2 py-0.5 transition-colors duration-fast',
              origin === 'disk' ? 'bg-surface-raised font-medium text-text-primary' : 'text-text-muted hover:text-text-primary',
            )}
          >
            Disk
          </button>
          <button
            type="button"
            disabled={disabled}
            onClick={() => {
              setOrigin('library');
              onRequestLibrary();
            }}
            className={cn(
              'rounded-sm px-2 py-0.5 transition-colors duration-fast',
              origin === 'library'
                ? 'bg-surface-raised font-medium text-text-primary'
                : 'text-text-muted hover:text-text-primary',
            )}
          >
            Library
          </button>
        </div>
      </div>

      {value ? (
        <div className="flex items-center gap-2 rounded-md border border-border-subtle bg-surface px-2.5 py-2">
          {value.kind === 'library' ? (
            <BookOpen className="h-4 w-4 shrink-0 text-accent" aria-hidden="true" />
          ) : (
            <FileText className="h-4 w-4 shrink-0 text-accent" aria-hidden="true" />
          )}
          <div className="min-w-0 flex-1">
            <p className="truncate text-ui font-medium text-text-primary">{documentSourceLabel(value)}</p>
            <p className="truncate text-xs text-text-muted">
              {value.kind === 'library' ? 'Lattice Library' : value.path}
            </p>
          </div>
          <button
            type="button"
            disabled={disabled}
            aria-label={`Clear ${label}`}
            onClick={() => onChange(null)}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-text-muted hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : origin === 'disk' ? (
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={disabled || picking}
          onClick={() => void onPickDiskFile()}
          className="w-full justify-start"
        >
          <FolderOpen className="h-4 w-4" aria-hidden="true" />
          {picking ? 'Choosing file…' : `Choose ${label.toLowerCase()} from disk…`}
        </Button>
      ) : (
        <div className="space-y-1.5">
          <div className="relative">
            <Search
              className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted"
              aria-hidden="true"
            />
            <input
              type="search"
              aria-label={`Search library for ${label}`}
              placeholder="Search your Lattice Library…"
              value={query}
              disabled={disabled}
              onChange={(event) => setQuery(event.target.value)}
              className="h-8 w-full rounded-md border border-border-default bg-surface pr-2.5 pl-8 text-xs text-text-primary placeholder:text-text-muted focus:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            />
          </div>
          <div className="max-h-36 overflow-y-auto rounded-md border border-border-subtle bg-surface">
            {libraryLoading ? (
              <p className="px-3 py-2 text-xs text-text-muted">Loading library documents…</p>
            ) : filteredDocs.length === 0 ? (
              <p className="px-3 py-2 text-xs text-text-muted">
                {libraryDocs.length === 0 ? 'No documents in your Library yet.' : 'No matching documents.'}
              </p>
            ) : (
              <ul className="divide-y divide-border-subtle">
                {filteredDocs.map((doc) => (
                  <li key={doc.id}>
                    <button
                      type="button"
                      disabled={disabled}
                      onClick={() => onChange({ kind: 'library', documentId: doc.id, title: doc.fileName })}
                      className="flex w-full items-center justify-between gap-2 px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                    >
                      <span className="min-w-0 truncate font-medium text-text-primary">{doc.fileName}</span>
                      <span className="shrink-0 uppercase text-[10px] text-text-muted">{doc.fileType}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export interface DocumentReviewDialogProps {
  onClose: () => void;
}

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/**
 * Start a review of a single document (calm reading & annotation) or compare
 * two versions side by side / in editorial redline, picking from disk or the
 * Lattice Library.
 */
export function DocumentReviewDialog({ onClose }: DocumentReviewDialogProps) {
  const navigate = useAppNavigate();
  const createReview = useCreateReview();
  const { pickFile, picking } = useFilePickers();
  const [mode, setMode] = useState<DocumentMode>('single');
  const [base, setBase] = useState<DocumentSourceDto | null>(null);
  const [head, setHead] = useState<DocumentSourceDto | null>(null);
  const [lens, setLens] = useState<ReviewLensDto>(DEFAULT_REVIEW_LENS);
  const [title, setTitle] = useState('');
  const [libraryRequested, setLibraryRequested] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const libraryQuery = useLibraryDocuments(libraryRequested);
  const busy = createReview.isPending;

  const identical = mode === 'compare' && sameSource(base, head);
  const ready = mode === 'single' ? head !== null : base !== null && head !== null && !identical;

  const defaultTitle =
    mode === 'single'
      ? head
        ? documentSourceLabel(head)
        : 'e.g. Q3 Strategy Memo'
      : base && head
        ? `${documentSourceLabel(base)} → ${documentSourceLabel(head)}`
        : 'e.g. Draft v1 → Draft v2';

  const pickInto = async (setter: (next: DocumentSourceDto) => void) => {
    const path = await pickFile();
    if (path) setter({ kind: 'file', path });
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready || busy || !head) return;
    setSubmitError(null);
    const comparison: DomainComparisonSpecDto =
      mode === 'compare' && base
        ? { mode: 'document_comparison', base, head }
        : { mode: 'document', head };
    const trimmedTitle = title.trim();
    const isDefaultLens = lens.kind === 'auto' && !lens.name && !lens.rubric;

    try {
      const created = await createReview.mutateAsync({
        root: null,
        comparison,
        title: trimmedTitle !== '' ? trimmedTitle : null,
        lens: isDefaultLens ? undefined : lens,
      });
      onClose();
      navigate(reviewPath(created.id));
    } catch (error) {
      setSubmitError(errorMessage(error));
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <form onSubmit={(event) => void handleSubmit(event)} className="contents">
          <DialogHeader>
            <DialogTitle>Review a document or draft</DialogTitle>
            <DialogDescription>
              Read and annotate a single document, or redline two versions side by side.
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            <NavigationTabs<DocumentMode>
              label="Document review mode"
              appearance="segmented"
              value={mode}
              options={DOCUMENT_MODES}
              onValueChange={(next) => {
                setMode(next);
                setSubmitError(null);
              }}
            />

            <div className="space-y-3">
              {mode === 'compare' && (
                <DocumentSourceField
                  label="Original version (Base)"
                  value={base}
                  onChange={setBase}
                  onPickDiskFile={() => pickInto(setBase)}
                  picking={picking}
                  disabled={busy}
                  libraryDocs={libraryQuery.data ?? []}
                  libraryLoading={libraryQuery.isPending}
                  onRequestLibrary={() => setLibraryRequested(true)}
                />
              )}
              <DocumentSourceField
                label={mode === 'compare' ? 'Revised version (Head)' : 'Document'}
                value={head}
                onChange={setHead}
                onPickDiskFile={() => pickInto(setHead)}
                picking={picking}
                disabled={busy}
                libraryDocs={libraryQuery.data ?? []}
                libraryLoading={libraryQuery.isPending}
                onRequestLibrary={() => setLibraryRequested(true)}
              />
            </div>

            {identical && (
              <p role="alert" className="text-xs text-danger-fg">
                Choose two different documents to compare.
              </p>
            )}

            <div className="grid gap-3 sm:grid-cols-2">
              <div>
                <span className="mb-1.5 block text-xs font-medium text-text-secondary">Review lens</span>
                <LensPicker value={lens} onChange={setLens} align="start" className="w-full max-w-none justify-between" />
              </div>
              <Input
                label="Title (optional)"
                placeholder={defaultTitle}
                value={title}
                disabled={busy}
                onChange={(event) => setTitle(event.target.value)}
              />
            </div>

            {submitError && (
              <p role="alert" className="text-xs text-danger-fg">
                {submitError}
              </p>
            )}
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" disabled={!ready || busy}>
              {busy ? 'Starting…' : 'Start review'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
