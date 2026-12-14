import { useCallback, useState } from 'react';

import { FolderTree } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { Button } from '@/components/ui/button';
import type {
  CorpusEntryDto,
  CorpusSearchHitDto,
  CorpusSortField,
  CorpusSortOrder,
  CorpusSourceDto,
} from '@/features/corpus';
import type { SortField, SortOrder, ViewMode } from '@/types/fileBrowser';

import { CorpusContextMenu } from './CorpusContextMenu';
import { CorpusListView } from './CorpusListView';
import { CorpusSearchView } from './CorpusSearchView';
import { CorpusTreeView } from './CorpusTreeView';

interface CorpusBrowserViewProps {
  source: CorpusSourceDto;
  viewMode: ViewMode;
  searchQuery: string;
  sortField: SortField;
  sortOrder: SortOrder;
  onEntryOpen: (_source: CorpusSourceDto, _entry: CorpusEntryDto, _hit?: CorpusSearchHitDto) => void;
  onOpenInExplorer: (_rootPath: string, _entryPath?: string, _line?: number | null) => void;
}

function mapSortField(sortField: SortField): CorpusSortField {
  switch (sortField) {
    case 'name':
      return 'name';
    case 'size':
      return 'size';
    case 'modified':
      return 'modified';
    default:
      return 'path';
  }
}

export function describeCorpusStatus(source: CorpusSourceDto): string {
  if (!source.exists) return 'Folder missing on disk';
  const { indexStatus } = source;
  switch (indexStatus.state) {
    case 'indexed':
      return `${source.entryCount.toLocaleString()} ${source.entryCount === 1 ? 'file' : 'files'} indexed`;
    case 'indexing':
      return `Indexing ${indexStatus.filesIndexed.toLocaleString()} of ${indexStatus.filesTotal.toLocaleString()} files…`;
    case 'partial':
      return `${source.entryCount.toLocaleString()} indexed · partially embedded`;
    case 'notIndexed':
      return 'Not indexed yet';
    case 'refused':
      return indexStatus.message ?? 'Indexing unavailable for this folder';
    case 'error':
      return indexStatus.message ?? 'Index error';
  }
}

/**
 * Capability-driven browser surface for a `CorpusSource` selected in the Library rail.
 * Supports lazy tree expansion, cursor-paginated virtualized list, and isolated search.
 */
export function CorpusBrowserView({
  source,
  viewMode,
  searchQuery,
  sortField,
  sortOrder,
  onEntryOpen,
  onOpenInExplorer,
}: CorpusBrowserViewProps) {
  const [contextMenu, setContextMenu] = useState<{
    entry: CorpusEntryDto;
    position: { x: number; y: number };
  } | null>(null);

  const handleEntryOpen = useCallback(
    (entry: CorpusEntryDto) => {
      if (entry.kind !== 'file' || !source.capabilities.readable) return;
      onEntryOpen(source, entry);
    },
    [onEntryOpen, source],
  );

  const handleHitOpen = useCallback(
    (entry: CorpusEntryDto, hit: CorpusSearchHitDto) => {
      if (!source.capabilities.readable) return;
      onEntryOpen(source, entry, hit);
    },
    [onEntryOpen, source],
  );

  const handleContextMenu = useCallback(
    (event: React.MouseEvent, entry: CorpusEntryDto) => {
      const rect = event.currentTarget.getBoundingClientRect();
      setContextMenu({
        entry,
        position: {
          x: event.clientX || rect.left,
          y: event.clientY || rect.bottom,
        },
      });
    },
    [],
  );

  const canOpenInExplorer = Boolean(source.capabilities.openInExplorer && source.rootPath);
  const statusLine = describeCorpusStatus(source);
  const hasSearchQuery = searchQuery.trim().length > 0 && source.capabilities.searchable;
  const corpusSortField = mapSortField(sortField);
  const corpusSortOrder: CorpusSortOrder = sortOrder;

  const isUnavailable =
    !source.exists ||
    source.indexStatus.state === 'notIndexed' ||
    source.indexStatus.state === 'refused' ||
    source.indexStatus.state === 'error';

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1 pb-2.5">
        <h2 className="min-w-0 truncate font-sans text-[15px] font-semibold tracking-[-0.015em] text-text-primary">
          {source.name}
        </h2>
        <span className="truncate text-xs tabular-nums text-text-muted" title={source.displayPath}>
          {statusLine}
        </span>
        {canOpenInExplorer ? (
          <Button
            type="button"
            variant="outline"
            onClick={() => {
              if (source.rootPath) onOpenInExplorer(source.rootPath);
            }}
            className="ml-auto shrink-0"
          >
            <FolderTree className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
            Open in Explorer
          </Button>
        ) : null}
      </div>

      <div className="flex min-h-0 flex-1 flex-col">
        {!source.exists ? (
          <div className="rounded-xl border border-border-subtle bg-surface p-6">
            <EmptyState
              title="Folder not found on disk."
              description={`${source.displayPath} could not be located. Reconnect or remove it in Explorer.`}
              action={
                canOpenInExplorer && source.rootPath
                  ? { label: 'Open in Explorer', onClick: () => onOpenInExplorer(source.rootPath!) }
                  : undefined
              }
            />
          </div>
        ) : isUnavailable && source.entryCount === 0 ? (
          <div className="rounded-xl border border-border-subtle bg-surface p-6">
            <EmptyState
              title={
                source.indexStatus.state === 'error'
                  ? 'Workspace index encountered an error.'
                  : source.indexStatus.state === 'refused'
                    ? 'This folder cannot be indexed.'
                    : 'This workspace has not been indexed yet.'
              }
              description={
                source.indexStatus.message ??
                'Open this folder in Explorer to build or repair its local search index.'
              }
              action={
                canOpenInExplorer && source.rootPath
                  ? { label: 'Open in Explorer', onClick: () => onOpenInExplorer(source.rootPath!) }
                  : undefined
              }
            />
          </div>
        ) : hasSearchQuery ? (
          <CorpusSearchView
            source={source}
            searchQuery={searchQuery}
            onHitOpen={handleHitOpen}
            onOpenInExplorer={onOpenInExplorer}
          />
        ) : viewMode === 'tree' ? (
          <CorpusTreeView
            source={source}
            onEntryOpen={handleEntryOpen}
            onEntryContextMenu={handleContextMenu}
            onOpenInExplorer={onOpenInExplorer}
          />
        ) : (
          <CorpusListView
            source={source}
            sortField={corpusSortField}
            sortOrder={corpusSortOrder}
            onEntryOpen={handleEntryOpen}
            onEntryContextMenu={handleContextMenu}
            onOpenInExplorer={onOpenInExplorer}
          />
        )}
      </div>

      {contextMenu ? (
        <CorpusContextMenu
          source={source}
          entry={contextMenu.entry}
          position={contextMenu.position}
          onClose={() => setContextMenu(null)}
          onPreview={source.capabilities.readable ? handleEntryOpen : undefined}
          onOpenInExplorer={canOpenInExplorer ? onOpenInExplorer : undefined}
        />
      ) : null}
    </div>
  );
}
