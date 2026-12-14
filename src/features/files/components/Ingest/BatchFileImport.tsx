import { type FC, useState, useCallback, useEffect, useMemo, useRef, type DragEvent } from 'react';

import { getCurrentWindow } from '@tauri-apps/api/window';
import { ArrowDown, ArrowUp, Upload, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { SettingsRow } from '@/components/ui/SettingsSection';
import { useApi } from '@/contexts/ApiContext';
import {
  assignCollectionDocumentsFromOperation,
  claimFileImportCompletionNotification,
  clearFileImportCompletionNotification,
  markFileImportCompletionHandled,
  registerJobCollectionWatcher,
} from '@/features/files/hooks/batchFileImportWatcher';
import { chooseFiles } from '@/features/files/hooks/filePickers';
import { useCustomCollectionsQuery, useCustomCollectionActions } from '@/features/files/hooks/useCustomCollectionsQuery';
import { hasUnsettledItems, useIndexing } from '@/features/files/hooks/useIndexing';
import { formatDisplayPath } from '@/features/files/model/documentMetadata';
import { useBatchFileImportStore } from '@/features/files/stores/batchFileImportStore';
import { useSpacesQuery } from '@/features/spaces/api/queries';
import { useToast } from '@/hooks/useToast';
import type { SourceGroup } from '@/lib/bindings';
import { getErrorMessage } from '@/lib/errorUtils';
import { cn } from '@/lib/utils';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import type { ConversationSpaceDto } from '@/types';
import type { CustomCollection } from '@/types/fileBrowser';
import { formatBytes } from '@/utils/formatters';
import {
  filterIndexablePaths,
  validateIndexablePath,
} from '@/utils/indexingFileValidation';
import { mimeTypeForPath } from '@/utils/mimeTypes';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { LibraryFilePicker } from './LibraryFilePicker';
import { RelatedSourceOptions } from './RelatedSourceOptions';

interface FileItem {
  path: string;
  name: string;
  size: number;
  type: string;
  status: 'pending' | 'queued' | 'importing' | 'success' | 'cancelled' | 'error';
  errorMessage?: string;
  jobId?: string;
}

interface BatchFileImportProps {
  onImportComplete?: (results: { successful: number; failed: number }) => void;
  onClose?: () => void;
  onReviewFailures?: () => void;
}

const isRetryableStatus = (status: FileItem['status']): boolean =>
  status === 'pending' || status === 'error';
const EMPTY_CUSTOM_COLLECTIONS: CustomCollection[] = [];
const EMPTY_SPACES: ConversationSpaceDto[] = [];
const NONE_SELECT_VALUE = '__none__';
const SUPPORTED_FORMAT_CHIPS = ['PDF', 'DOCX', 'Markdown', 'TXT', 'HTML', 'CSV / JSON', 'Code'];

export const BatchFileImport: FC<BatchFileImportProps> = ({
  onImportComplete,
  onClose,
  onReviewFailures,
}) => {
  const api = useApi();
  const { startBatchImport, cancelBatchImport, getOperation, operations, historyError } = useIndexing();
  const { toast } = useToast();
  const selectedConversationSpaceId = useConversationsStore((state) => state.selectedSpaceId);
  const collectionsQuery = useCustomCollectionsQuery();
  const customCollections = collectionsQuery.data ?? EMPTY_CUSTOM_COLLECTIONS;
  const collectionActions = useCustomCollectionActions();
  const [sourceGroup, setSourceGroup] = useState<SourceGroup | null>(null);
  const [files, setFiles] = useState<FileItem[]>([]);
  const [isImporting, setIsImporting] = useState(false);
  const [isCancelling, setIsCancelling] = useState(false);
  const [currentJobId, setCurrentJobId] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [selectedSpaceId, setSelectedSpaceId] = useState('');
  const selectedCollectionId = useBatchFileImportStore((state) => state.selectedCollectionId);
  const setSelectedCollectionId = useBatchFileImportStore((state) => state.setSelectedCollectionId);
  const spacesQuery = useSpacesQuery();
  const spaces = spacesQuery.data ?? EMPTY_SPACES;
  const [hasCustomizedSpaceScope, setHasCustomizedSpaceScope] = useState(false);
  const restoredImport = useRef(false);

  const selectedCount = files.filter((file) => isRetryableStatus(file.status) && !file.jobId).length;
  const canImport = selectedCount > 0 && !isImporting && (!sourceGroup || Boolean(sourceGroup.title.trim()));
  const manualCollections = useMemo(() => {
    const byId = new Map(customCollections.map((collection) => [collection.id, collection]));
    const buildLabel = (collection: CustomCollection): string => {
      const labels = [collection.name];
      const seen = new Set<string>([collection.id]);
      let parentId = collection.parentId;
      while (parentId) {
        if (seen.has(parentId)) break;
        const parent = byId.get(parentId);
        if (!parent) break;
        labels.unshift(parent.name);
        seen.add(parentId);
        parentId = parent.parentId;
      }
      return labels.join(' / ');
    };

    return customCollections
      .filter((collection) => collection.kind === 'manual')
      .map((collection) => ({
        id: collection.id,
        label: buildLabel(collection),
      }))
      .sort((a, b) => a.label.localeCompare(b.label));
  }, [customCollections]);
  const buildFileItem = useCallback((path: string): FileItem => {
    const name = path.split(/[\\/]/).pop() || path;
    const type = mimeTypeForPath(path) || 'application/octet-stream';

    return {
      path,
      name,
      size: 0,
      type,
      status: 'pending',
    };
  }, []);

  const addFilePaths = useCallback((paths: string[]) => {
    const { accepted, rejected } = filterIndexablePaths(paths);
    if (rejected.length > 0) {
      const rejectedNames = rejected
        .map(({ path }) => path.split(/[\\/]/).pop() || path)
        .slice(0, 3);
      const summary = rejected.length > 3
        ? `${rejectedNames.join(', ')} and ${rejected.length - 3} more`
        : rejectedNames.join(', ');
      toast.error(`Unsupported file type(s): ${summary}`);
    }

    setFiles((prev) => {
      const existing = new Set(prev.map((file) => file.path));
      const dedupedAccepted = accepted.filter((path) => {
        if (existing.has(path)) return false;
        existing.add(path);
        return true;
      });
      return [...prev, ...dedupedAccepted.map(buildFileItem)];
    });
  }, [buildFileItem, toast]);

  const handleFileSelect = useCallback(async () => {
    try {
      const selectedPaths = await chooseFiles(api);
      addFilePaths(selectedPaths);
    } catch (error) {
      toast.error(`Couldn't choose files: ${getErrorMessage(error)}`);
    }
  }, [addFilePaths, api, toast]);

  const handleDragOver = useCallback((e: DragEvent) => {
    e.preventDefault();
    setIsDragging(true);
  }, []);

  const handleDragLeave = useCallback((e: DragEvent) => {
    e.preventDefault();
    setIsDragging(false);
  }, []);

  const handleDrop = useCallback(async (e: DragEvent) => {
    e.preventDefault();
    setIsDragging(false);

    const droppedPaths: string[] = [];
    if (e.dataTransfer?.files?.length) {
      for (const file of Array.from(e.dataTransfer.files)) {
        const filePath = (file as File & { path?: string }).path;
        if (filePath) {
          droppedPaths.push(filePath);
        } else {
          const validation = validateIndexablePath(file.name);
          if (!validation.ok) {
            toast.error(`Unsupported file type: ${file.name}`);
          } else {
            toast.error(
              `Dropped file "${file.name}" is missing a filesystem path. Please use the file picker.`
            );
          }
        }
      }
    }

    if (droppedPaths.length > 0) {
      addFilePaths(droppedPaths);
    }
  }, [addFilePaths, toast]);

  useEffect(() => {
    let mounted = true;
    let unlisten: (() => void) | null = null;

    Promise.resolve().then(() => getCurrentWindow()
      .onDragDropEvent((event) => {
        if (!mounted) return;

        if (event.payload.type === 'over') {
          setIsDragging(true);
          return;
        }

        if (event.payload.type === 'drop') {
          setIsDragging(false);
          if (event.payload.paths?.length) {
            addFilePaths(event.payload.paths);
          }
          return;
        }

        if (event.payload.type === 'leave') {
          setIsDragging(false);
        }
      }))
      .then((unlistenFn) => {
        if (!mounted) {
          unlistenFn();
          return;
        }
        unlisten = unlistenFn;
      })
      .catch((error) => {
        console.error('[BatchFileImport] Failed to listen for file drops:', error);
      });

    return () => {
      mounted = false;
      unlisten?.();
    };
  }, [addFilePaths]);

  useEffect(() => {
    if (hasCustomizedSpaceScope) {
      return;
    }
    if (!selectedSpaceId && selectedConversationSpaceId) {
      setSelectedSpaceId(selectedConversationSpaceId);
    }
  }, [hasCustomizedSpaceScope, selectedConversationSpaceId, selectedSpaceId]);

  const handleRemoveFile = useCallback((path: string) => {
    setFiles((prev) => prev.filter((f) => f.path !== path));
  }, []);

  const handleStartImport = useCallback(async () => {
    if (!canImport) return;

    try {
      setIsImporting(true);
      const collectionIdForRun = selectedCollectionId;
      const retryableFiles = files.filter((file) => isRetryableStatus(file.status) && !file.jobId);
      const filePaths = retryableFiles.map((file) => file.path);
      const result = sourceGroup
        ? await startBatchImport(filePaths, selectedSpaceId || undefined, { sourceGroup })
        : await startBatchImport(filePaths, selectedSpaceId || undefined);

      if (result.ok && result.data) {
        clearFileImportCompletionNotification(result.data);
        if (collectionIdForRun) {
          registerJobCollectionWatcher({
            jobId: result.data,
            collectionId: collectionIdForRun,
            api,
            addDocuments: collectionActions.addDocuments,
          });
        }
        setCurrentJobId(result.data);

        setFiles((prev) =>
          prev.map((f) =>
            isRetryableStatus(f.status) && !f.jobId ? { ...f, jobId: result.data, status: 'queued' as const, errorMessage: undefined } : f
          )
        );
      } else {
        const detail: unknown = !result.ok ? result.details?.details : undefined;
        throw new Error(typeof detail === 'string' && detail.trim() ? detail : result.ok ? 'Import did not return a job ID' : result.error);
      }
    } catch (error) {
      console.error('[BatchFileImport] Import failed:', error);
      const errorMsg = getErrorMessage(error);
      setIsImporting(false);
      setFiles((prev) =>
        prev.map((f) => f.jobId || f.status === 'success' ? f : {
          ...f,
          status: 'error' as const,
          errorMessage: errorMsg,
        })
      );
    }
  }, [
    api,
    canImport,
    collectionActions.addDocuments,
    files,
    selectedCollectionId,
    selectedSpaceId,
    sourceGroup,
    startBatchImport,
  ]);

  const startNewImport = useCallback(() => {
    // History owns submitted jobs. Dismissing this preview must not immediately
    // restore the same failed job or reuse its source identity and positions.
    restoredImport.current = true;
    setFiles(current => current.filter(file => !file.jobId));
    setCurrentJobId(null);
    setSourceGroup(null);
  }, []);

  const handleCancel = useCallback(async () => {
    if (isImporting && currentJobId) {
      setIsCancelling(true);
      try {
        const result = await cancelBatchImport(currentJobId);
        if (!result.ok) {
          toast.error(`Couldn't cancel import: ${result.error}`);
          return;
        }
        // A successful cancel says the job stopped, not what became of each
        // file. The file already in flight may still finish indexing, so keep
        // watching the job and let its item statuses decide.
        toast.info('Import cancelled');
      } catch (error) {
        toast.error(`Couldn't cancel import: ${getErrorMessage(error)}`);
      } finally {
        setIsCancelling(false);
      }
      return;
    }

    if (onClose) {
      onClose();
    } else {
      startNewImport();
      setFiles([]);
    }
  }, [cancelBatchImport, currentJobId, isImporting, onClose, startNewImport, toast]);

  // Restore failures as well as active work after navigation or a restart.
  useEffect(() => {
    if (restoredImport.current || currentJobId || isImporting || files.length > 0) return;
    const active = Array.from(operations.values()).find((operation) =>
      (['pending', 'processing'].includes(operation.status) || operation.failedFiles > 0) && operation.items?.length
    );
    if (!active?.items) return;
    restoredImport.current = true;
    const isAlreadyFinished =
      !['pending', 'processing'].includes(active.status) || Boolean(active.restoredFromHistory);
    if (isAlreadyFinished) {
      markFileImportCompletionHandled(active.id);
    }
    setFiles(active.items.map((item) => ({ ...buildFileItem(item.target || item.url || ''), jobId: active.id })));
    setCurrentJobId(active.id);
    setIsImporting(!isAlreadyFinished);
  }, [operations, currentJobId, isImporting, files.length, buildFileItem]);

  // Watch operation progress and completion
  useEffect(() => {
    if (!currentJobId) return;

    const operation = getOperation(currentJobId);
    if (!operation) return;


    if (operation.items && operation.items.length > 0) {
      const itemsByTarget = new Map(
        operation.items.map((entry) => [entry.target ?? entry.url ?? '', entry] as const),
      );
      setFiles((prev) => {
        let changed = false;
        const next = prev.map((file) => {
          const item = itemsByTarget.get(file.path);
          if (!item) return file;

          const normalized = item.status.toLowerCase();
          const nextStatus: FileItem['status'] =
            normalized === 'completed'
              ? 'success'
              : normalized === 'failed'
                ? 'error'
                : normalized === 'cancelled'
                  ? 'cancelled'
                : normalized === 'pending'
                  ? 'queued'
                  : 'importing';

          const errorMessage = item.errorMessage || (nextStatus === 'error' ? 'Import failed' : undefined);
          if (file.status === nextStatus && file.errorMessage === errorMessage) return file;
          changed = true;
          return {
            ...file,
            status: nextStatus,
            errorMessage,
          };
        });
        return changed ? next : prev;
      });
    } else {
      // Aggregate counts cannot identify which files succeeded. Only mark all
      // successful when the entire job succeeded; otherwise retain uncertainty.
      setFiles((prev) => {
        if (operation.status !== 'completed' || operation.failedFiles > 0 || operation.successfulFiles !== operation.totalFiles) return prev;
        const updated = [...prev];
        const processedCount = operation.processedFiles;

        for (let i = 0; i < processedCount && i < updated.length; i++) {
          if (['importing', 'queued'].includes(updated[i].status)) {
            updated[i] = { ...updated[i], status: 'success' };
          }
        }

        return updated;
      });
    }

    assignCollectionDocumentsFromOperation(operation, {
      addDocuments: collectionActions.addDocuments,
      toast,
    });

    if (operation.status === 'completed') {
      setIsImporting(false);
      setCurrentJobId(null);

      if (claimFileImportCompletionNotification(operation.id)) {
        onImportComplete?.({
          successful: operation.successfulFiles,
          failed: operation.failedFiles,
        });
      }
    } else if (operation.status === 'cancelled' && !hasUnsettledItems(operation)) {
      // Every file now carries a backend outcome; whatever is still queued here
      // was never started and is the only thing cancellation applies to.
      setFiles((prev) => prev.map((file) =>
        ['importing', 'queued'].includes(file.status)
          ? { ...file, status: 'cancelled' as const }
          : file
      ));
      setIsImporting(false);
      setCurrentJobId(null);
    } else if (operation.status === 'error') {
      console.error('[BatchFileImport] Job failed:', operation.error);

      setIsImporting(false);
      setCurrentJobId(null);

      // Mark all remaining as error
      setFiles((prev) =>
        prev.map((f) => ({
          ...f,
          status: ['importing', 'queued'].includes(f.status) ? 'error' as const : f.status,
          errorMessage: ['importing', 'queued'].includes(f.status) ? operation.error || 'Import failed' : f.errorMessage,
        }))
      );

      if (claimFileImportCompletionNotification(operation.id)) {
        onImportComplete?.({
          successful: operation.successfulFiles,
          failed: operation.failedFiles,
        });
      }
    }
  }, [currentJobId, getOperation, onImportComplete, collectionActions, toast]);

  return (
    <div>
      {historyError && <p role="alert" className="mb-4 text-sm text-text-secondary">Previous import results could not be loaded: {historyError}. Open History to refresh their status.</p>}
      <div
        className={cn(
          'rounded-xl border border-dashed px-6 py-11 text-center transition-colors duration-fast',
          isDragging
            ? 'border-accent bg-accent-muted/40'
            : 'border-border-default bg-surface/60 hover:border-border-strong'
        )}
        onDrop={handleAsyncEvent(handleDrop)}
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
      >
        <div className="mx-auto mb-3 flex h-10 w-10 items-center justify-center rounded-xl bg-surface text-text-secondary shadow-control">
          <Upload className="h-4 w-4" strokeWidth={1.75} aria-hidden="true" />
        </div>
        <p className="text-sm font-medium text-text-primary">
          Drop files here, or{' '}
          <button
            type="button"
            onClick={handleAsyncEvent(handleFileSelect)}
            disabled={isImporting}
            className="rounded-xs text-accent transition-colors duration-fast hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50"
          >
            choose files
          </button>
        </p>
        <p className="mt-1.5 text-xs text-text-muted">
          PDF, DOCX, RTF, ODT, XLSX, PPTX, TXT, MD, HTML, CSV, JSON, code
        </p>
        <div className="mt-3.5 flex flex-wrap items-center justify-center gap-1.5">
          {SUPPORTED_FORMAT_CHIPS.map((fmt) => (
            <span
              key={fmt}
              className="inline-flex items-center rounded-md bg-surface-sunken px-2 py-0.5 text-[11px] font-medium text-text-secondary ring-1 ring-inset ring-border-subtle"
            >
              {fmt}
            </span>
          ))}
        </div>
      </div>

      <div className="mt-6 border-t border-border-subtle">
        <SettingsRow label="Add to space" htmlFor="batch-file-space-select">
          <Select
            value={selectedSpaceId || NONE_SELECT_VALUE}
            onValueChange={(value) => {
              setHasCustomizedSpaceScope(true);
              setSelectedSpaceId(value === NONE_SELECT_VALUE ? '' : value);
            }}
            disabled={isImporting || spacesQuery.isLoading}
          >
            <SelectTrigger id="batch-file-space-select" className="w-[220px]">
              <SelectValue placeholder="None" />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={NONE_SELECT_VALUE}>None</SelectItem>
              {spaces.map((space) => (
                <SelectItem key={space.id} value={space.id}>
                  {space.icon ? `${space.icon} ` : ''}{space.name}{space.isArchived ? ' (archived)' : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>

        <SettingsRow
          label="Add to collection"
          htmlFor={manualCollections.length > 0 ? 'batch-file-collection-select' : undefined}
        >
          {manualCollections.length === 0 ? (
            collectionsQuery.error ? (
              <span role="alert" className="text-xs text-danger-fg">
                Collections unavailable: {collectionsQuery.error.message}{' '}
                <button type="button" className="underline" onClick={() => { void collectionsQuery.refetch(); }}>Retry</button>
              </span>
            ) : <span className="text-xs text-text-muted">No collections yet</span>
          ) : (
            <Select
              value={selectedCollectionId || NONE_SELECT_VALUE}
              onValueChange={(value) => setSelectedCollectionId(value === NONE_SELECT_VALUE ? '' : value)}
              disabled={isImporting}
            >
              <SelectTrigger id="batch-file-collection-select" className="w-[220px]">
                <SelectValue placeholder="None" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={NONE_SELECT_VALUE}>None</SelectItem>
                {manualCollections.map((collection) => (
                  <SelectItem key={collection.id} value={collection.id}>
                    {collection.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        </SettingsRow>
      </div>

      <LibraryFilePicker disabled={isImporting} onAdd={addFilePaths} />
      {(() => {
        const hasJobFiles = files.some((file) => Boolean(file.jobId));
        const hasJobErrors = files.some((file) => file.status === 'error' && Boolean(file.jobId));
        const hasLocalErrors = files.some((file) => file.status === 'error' && !file.jobId);
        const errorCount = hasJobErrors
          ? files.reduce((count, file) => count + (file.status === 'error' ? 1 : 0), 0)
          : 0;
        const canReorder = Boolean(sourceGroup?.ordered) && !hasJobFiles;
        return (
          <>
      {!isImporting && hasJobFiles && (
        <div className="mt-4 space-y-1">
          <Button variant="secondary" onClick={startNewImport}>Start a new import</Button>
          <p className="text-xs text-text-muted">Configure a different book or source. Previous import results and retries stay in History.</p>
        </div>
      )}
      <RelatedSourceOptions value={sourceGroup} onChange={setSourceGroup} disabled={isImporting || hasJobFiles} />

      {isImporting && currentJobId && (() => {
        const operation = getOperation(currentJobId);
        const progress = operation?.totalFiles
          ? Math.round((operation.processedFiles / operation.totalFiles) * 100)
          : 0;

        return (
          <div className="mt-4 space-y-1 text-sm text-text-muted" role="status">
            <p className="tabular-nums">
              {operation?.processedFiles ?? 0} of {operation?.totalFiles ?? files.length} files processed · {progress}%
            </p>
            <p>
              {operation?.currentFile
                ? `Processing ${operation.currentFile.split(/[\\/]/).pop()} — extracting text and building search index`
                : 'Preparing PDFs and building search indexes…'}
            </p>
            {operation?.error && <p role="alert">{operation.error}</p>}
            {Boolean(operation?.failedFiles) && <p>{operation?.failedFiles} failed</p>}
          </div>
        );
      })()}

      {hasJobErrors && (
        <div role="status" className="mt-4 text-sm text-text-secondary">
          <p>{errorCount} {errorCount === 1 ? 'file failed' : 'files failed'}. Details are saved in History.</p>
          <button type="button" onClick={onReviewFailures} className="mt-1 text-accent underline underline-offset-2">
            Retry or replace failed files
          </button>
        </div>
      )}

      {files.length > 0 && (
        <div className="mt-8">
          <h2 className="pb-2 font-sans text-base font-semibold tracking-[-0.02em] text-text-primary">
            {files.length} {files.length === 1 ? 'file' : 'files'}{sourceGroup?.ordered ? ' · reading order' : ''}
          </h2>
          <div className="flex items-center gap-2">
            {sourceGroup?.ordered && <Button variant="ghost" disabled={isImporting || hasJobFiles} onClick={() => setFiles(current => [...current].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true })))}>Sort by filename</Button>}
            {files.length > 1 && (
              <Button
                variant="ghost"
                disabled={isImporting || hasJobFiles}
                onClick={() => setFiles(current => [...current].reverse())}
              >
                Reverse order
              </Button>
            )}
          </div>
          <div className="border-t border-border-subtle">
            {files.map((file, index) => (
              <FileListItem
                key={file.path}
                file={file}
                position={sourceGroup?.ordered ? index : undefined}
                onMove={canReorder ? (direction) => setFiles(current => {
                  const next = [...current]; const target = index + direction;
                  if (target < 0 || target >= next.length) return current;
                  [next[index], next[target]] = [next[target], next[index]];
                  return next;
                }) : undefined}
                isLast={index === files.length - 1}
                onRemove={handleRemoveFile}
                disabled={isImporting}
              />
            ))}
          </div>
        </div>
      )}



      <div className="mt-6 flex shrink-0 items-center justify-end gap-2">
        <Button
          variant="ghost"
          onClick={handleAsyncEvent(handleCancel)}
          disabled={isCancelling || (isImporting && !currentJobId)}
        >
          {isCancelling ? 'Cancelling…' : 'Cancel'}
        </Button>
        <Button onClick={handleAsyncEvent(handleStartImport)} disabled={!canImport}>
          {isImporting
            ? 'Importing…'
            : selectedCount > 0
              ? `${hasLocalErrors ? 'Retry' : 'Import'} ${selectedCount} ${selectedCount === 1 ? 'file' : 'files'}`
              : 'Import'}
        </Button>
      </div>
          </>
        );
      })()}
    </div>
  );
};

interface FileListItemProps {
  position?: number;
  onMove?: (direction: number) => void;
  isLast?: boolean;
  file: FileItem;
  onRemove: (path: string) => void;
  disabled?: boolean;
}

/** Status as plain muted text. No badges, no colored dots. */
const statusLabel = (file: FileItem): string => {
  switch (file.status) {
    case 'queued':
      return 'Queued';
    case 'importing':
      return 'Processing…';
    case 'success':
      return 'Imported';
    case 'cancelled':
      return 'Cancelled';
    case 'error':
      return file.errorMessage ? `Failed — ${file.errorMessage}` : 'Failed';
    default:
      return '';
  }
};



const FileListItem: FC<FileListItemProps> = ({ file, onRemove, disabled, position, onMove, isLast }) => {
  const meta = file.size > 0
    ? formatBytes(file.size)
    : formatDisplayPath(file.path) ?? file.path.slice(0, file.path.length - file.name.length).replace(/[\\/]$/, '');
  const status = statusLabel(file);

  return (
    <div className="flex items-center gap-3 border-b border-border-subtle py-3">
      {position !== undefined && <span className="text-xs tabular-nums text-text-muted">{position + 1}</span>}
      {onMove && <div className="flex shrink-0">
        <IconButton label={`Move ${file.name} up`} disabled={disabled || position === 0} onClick={() => onMove(-1)}><ArrowUp /></IconButton>
        <IconButton label={`Move ${file.name} down`} disabled={disabled || isLast} onClick={() => onMove(1)}><ArrowDown /></IconButton>
      </div>}
      <div className="min-w-0 flex-1">
        <div className="truncate text-sm text-text-primary">{file.name}</div>
        {meta && <div className="truncate text-xs text-text-muted" title={file.path}>{meta}</div>}
        {file.status === 'error' && (
          <p className="mt-1 wrap-break-word text-xs text-danger-fg">{status}</p>
        )}
      </div>
      {status && file.status !== 'error' && (
        <span className="max-w-[240px] shrink-0 truncate text-xs text-text-muted">{status}</span>
      )}
      {!disabled && (file.status === 'pending' || file.status === 'error') && (
        <IconButton label="Remove file" onClick={() => onRemove(file.path)} className="shrink-0">
          <X />
        </IconButton>
      )}
    </div>
  );
};
