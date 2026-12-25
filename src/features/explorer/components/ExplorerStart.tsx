import { useMemo, useState } from 'react';

import { Folder, FolderOpen, FolderTree, GitBranch, GitCompareArrows, Search } from 'lucide-react';

import { Skeleton } from '@/components/Skeleton/Skeleton';
import { Button, PageHeader } from '@/components/ui';
import {
  CORPUS_PROVIDER,
  normalizePathForCompare,
  useCorpusSourcesQuery,
  type CorpusSourceDto,
} from '@/features/corpus';

import { YourFolders } from './ExplorerFolders';
import { useExplorerFolders, type ExplorerFolder } from '../hooks/useExplorerFolders';
import { count, tildePath } from '../model/indexProgress';

export interface ExplorerStartProps {
  /** The root being opened, if any. */
  opening: string | null;
  /** Opens the system folder picker, starting at `defaultPath` when given. */
  onChoose: (_defaultPath?: string) => void;
  onOpen: (_folder: Pick<ExplorerFolder, 'root' | 'name'>) => void;
}

/** Two folder cards' worth of placeholder, in the grid the real ones use. */
function FolderCardsSkeleton() {
  return (
    <div role="status" aria-label="Loading your folders" className="grid grid-cols-1 gap-3 sm:grid-cols-2">
      {[0, 1].map((card) => (
        <div key={card} className="rounded-xl border border-border-subtle bg-surface p-4">
          <div className="flex items-start gap-3">
            <Skeleton width={36} height={36} className="shrink-0" />
            <div className="min-w-0 flex-1 space-y-2 pt-0.5">
              <Skeleton width="45%" height={14} />
              <Skeleton width="70%" height={11} />
            </div>
          </div>
          <div className="mt-3 border-t border-border-subtle pt-2.5">
            <Skeleton width={110} height={20} />
          </div>
        </div>
      ))}
    </div>
  );
}

/**
 * Explorer start screen: editorial PageHeader with a calm `--action` primary
 * "Choose a folder" CTA and a structured 2-column grid of indexed folder
 * workspace cards, plus a capability-driven "From your Library" section.
 */
export function ExplorerStart({ opening, onChoose, onOpen }: ExplorerStartProps) {
  const list = useExplorerFolders();
  const corpusSourcesQuery = useCorpusSourcesQuery();
  const hasFolders = (list.folders?.length ?? 0) > 0;
  const loading = list.folders === null && list.error === null;
  const recent = list.folders?.find((folder) => folder.exists)?.root;
  const busy = opening !== null;

  const explorerRoots = useMemo(
    () => new Set((list.folders ?? []).map((folder) => normalizePathForCompare(folder.root))),
    [list.folders],
  );

  const [retryingLibrary, setRetryingLibrary] = useState<{
    isError: boolean;
    detail: string;
  } | null>(null);
  const providerErrors = corpusSourcesQuery.data?.providerErrors ?? [];
  const libraryProviderErrors = providerErrors.filter((err) => err.provider !== CORPUS_PROVIDER.explorer);
  const liveHasLibraryWarning = corpusSourcesQuery.isError || libraryProviderErrors.length > 0;
  const liveLibraryWarningDetail = corpusSourcesQuery.isError
    ? corpusSourcesQuery.error instanceof Error
      ? corpusSourcesQuery.error.message
      : 'Library folders couldn\u2019t be loaded.'
    : Array.from(new Set(libraryProviderErrors.map((err) => err.message).filter(Boolean))).join(
        '; ',
      );
  const isRetryingLibraryWarning = retryingLibrary !== null || corpusSourcesQuery.isRefetching;
  const hasLibraryWarning = liveHasLibraryWarning || retryingLibrary !== null;
  const libraryWarningIsError = liveHasLibraryWarning
    ? corpusSourcesQuery.isError
    : (retryingLibrary?.isError ?? false);
  const libraryWarningDetail = liveHasLibraryWarning
    ? liveLibraryWarningDetail
    : (retryingLibrary?.detail ?? 'Library folders couldn\u2019t be loaded.');

  const handleRetryLibrary = () => {
    if (corpusSourcesQuery.isFetching) return;
    setRetryingLibrary({
      isError: libraryWarningIsError,
      detail: libraryWarningDetail,
    });
    void corpusSourcesQuery.refetch().finally(() => {
      setRetryingLibrary(null);
    });
  };

  const librarySources = useMemo(
    () =>
      (corpusSourcesQuery.data?.sources ?? []).filter(
        (source): source is CorpusSourceDto & { rootPath: string } =>
          source.capabilities.openInExplorer &&
          source.capabilities.inVaultSearch &&
          source.exists &&
          typeof source.rootPath === 'string' &&
          source.rootPath.length > 0 &&
          !explorerRoots.has(normalizePathForCompare(source.rootPath)),
      ),
    [corpusSourcesQuery.data?.sources, explorerRoots],
  );

  const showLibrarySection = librarySources.length > 0 || hasLibraryWarning;

  return (
    <div
      aria-busy={loading || undefined}
      className="flex flex-1 justify-center overflow-y-auto bg-bg px-6 py-10"
    >
      <div className="w-full max-w-[960px]">
        <PageHeader
          title="Folder Explorer"
          description="Browse, preview, and chat inside any local folder."
          actions={
            <Button
              type="button"
              disabled={busy}
              onClick={() => onChoose(recent)}
            >
              <FolderOpen className="h-4 w-4" strokeWidth={1.75} aria-hidden="true" />
              {busy ? 'Opening…' : 'Choose a folder'}
            </Button>
          }
        />

        {loading && <FolderCardsSkeleton />}

        {!loading && list.error && !hasFolders && (
          <div role="alert" className="mb-6 flex items-start justify-between gap-4 rounded-xl border border-border-subtle bg-surface px-4 py-3">
            <p className="min-w-0 wrap-break-word text-sm text-danger-fg">Your folders couldn&apos;t be listed: {list.error}</p>
            <button
              type="button"
              onClick={() => void list.reload()}
              className="shrink-0 text-sm font-medium text-text-primary underline underline-offset-2 hover:opacity-80"
            >
              Try again
            </button>
          </div>
        )}

        {!loading && !hasFolders && (
          <div className="rounded-xl border border-border-subtle bg-surface p-6">
            <div className="flex items-start gap-4">
              <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-accent-muted text-accent ring-1 ring-inset ring-accent/12">
                <FolderTree className="h-5 w-5" strokeWidth={1.65} aria-hidden="true" />
              </span>
              <div className="min-w-0 flex-1">
                <h2 className="font-sans text-md font-semibold tracking-[-0.02em] text-text-primary">
                  Open a local folder workspace
                </h2>
                <p className="mt-1.5 text-sm leading-relaxed text-text-secondary">
                  Browse documents, notes, or code right where they live.
                </p>
                <p className="mt-2 text-sm leading-relaxed text-text-secondary">
                  Folders are indexed in Lattice&apos;s app data (never inside your folder) for search and chat.
                </p>
              </div>
            </div>
          </div>
        )}

        <YourFolders list={list} opening={opening} onOpen={onOpen} />

        {showLibrarySection && (
          <section aria-labelledby="explorer-library-folders" className="mt-8">
            <div className="flex items-baseline justify-between gap-3">
              <h2
                id="explorer-library-folders"
                className="text-xxs font-medium uppercase tracking-[.08em] text-text-muted"
              >
                From your Library
              </h2>
              {librarySources.length > 0 ? (
                <p className="text-xs tabular-nums text-text-muted">
                  {count(librarySources.length)} {librarySources.length === 1 ? 'folder' : 'folders'}
                </p>
              ) : null}
            </div>

            {hasLibraryWarning ? (
              <div
                role={libraryWarningIsError ? 'alert' : 'status'}
                title={libraryWarningDetail}
                className="mt-2.5 flex items-center justify-between gap-3 rounded-lg border border-border-subtle bg-surface px-3 py-2 text-xs text-text-secondary"
              >
                <span className="min-w-0">
                  {libraryWarningIsError
                    ? 'Library folders couldn\u2019t be loaded.'
                    : 'Couldn\u2019t load all Library folders.'}
                </span>
                <button
                  type="button"
                  disabled={isRetryingLibraryWarning || corpusSourcesQuery.isFetching}
                  onClick={handleRetryLibrary}
                  className="shrink-0 font-medium text-text-primary underline underline-offset-2 transition-opacity hover:opacity-80 disabled:cursor-not-allowed disabled:opacity-50"
                >
                  {isRetryingLibraryWarning ? 'Retrying…' : 'Retry'}
                </button>
              </div>
            ) : null}

            {librarySources.length > 0 ? (
              <ul className="mt-3 grid grid-cols-1 gap-3 sm:grid-cols-2">
                {librarySources.map((source) => {
                  const display = tildePath(source.rootPath, list.home);
                  const isOpening = opening === source.rootPath;
                  return (
                    <li
                      key={source.id}
                      className="flex flex-col rounded-xl border border-border-subtle bg-surface transition-[border-color,background-color] duration-fast hover:border-border-default hover:bg-surface-raised/50"
                    >
                      <button
                        type="button"
                        disabled={busy}
                        aria-busy={isOpening || undefined}
                        onClick={() => onOpen({ root: source.rootPath, name: source.name })}
                        title={`Open ${source.rootPath}`}
                        className="flex flex-1 rounded-xl p-4 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring disabled:cursor-default"
                      >
                        <div className="flex min-w-0 flex-1 flex-col gap-3">
                          <div className="flex min-w-0 items-start gap-3">
                            <span
                              aria-hidden="true"
                              className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-surface-sunken text-text-muted ring-1 ring-inset ring-border-subtle"
                            >
                              <Folder className="h-[18px] w-[18px]" strokeWidth={1.5} />
                            </span>
                            <div className="min-w-0 flex-1">
                              <div className="truncate font-sans text-sm font-semibold leading-snug tracking-[-0.02em] text-text-primary">
                                {source.name}
                              </div>
                              <div className="mt-0.5 truncate text-xs text-text-muted" title={source.rootPath}>
                                {display}
                              </div>
                            </div>
                          </div>

                          <div className="flex items-center justify-between gap-2 border-t border-border-subtle pt-2.5">
                            <span className="inline-flex h-5 items-center rounded-full bg-[hsl(var(--text-primary)/0.055)] px-2 text-xxs font-medium tabular-nums leading-none text-text-secondary">
                              Library · {count(source.entryCount)} {source.entryCount === 1 ? 'file' : 'files'}
                            </span>
                          </div>
                        </div>
                      </button>
                    </li>
                  );
                })}
              </ul>
            ) : null}
          </section>
        )}

        {hasFolders && (
          <p className="mt-4 text-xs leading-5 text-text-muted">
            Indexes live in Lattice&apos;s app data, not inside your folders.
          </p>
        )}

        <div
          aria-label="Explorer workflow tips"
          className="mt-8 grid grid-cols-1 gap-4 border-t border-border-subtle pt-5 sm:grid-cols-3"
        >
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <GitBranch className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              <span className="font-medium text-text-secondary">Code Tangents.</span>{' '}
              Highlight code or click line numbers, then press <kbd className="kbd">T</kbd> or right-click.
            </p>
          </div>
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <GitCompareArrows className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              <span className="font-medium text-text-secondary">Jump to Review.</span>{' '}
              Switch to Reviewer anytime to inspect local Git diffs and annotate changes.
            </p>
          </div>
          <div className="flex items-start gap-2.5 text-xs leading-relaxed text-text-muted">
            <Search className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.6} aria-hidden="true" />
            <p className="min-w-0">
              <span className="font-medium text-text-secondary">Local semantic search.</span>{' '}
              Search by meaning and chat across any folder without leaving your machine.
            </p>
          </div>
        </div>
      </div>
    </div>
  );
}
