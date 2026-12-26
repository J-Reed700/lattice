/**
 * Library — the corpus surface.
 *
 * Header (title + one data line + view toggles), one toolbar row, an optional
 * rail of the things the corpus is organised by, and the documents themselves
 * as hairline rows. No cards, no badges, no explanatory copy.
 */

import { useState, useCallback, useEffect, useMemo, useRef } from 'react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import { FileBrowserSkeleton } from '@/components/Skeleton';
import { Button } from '@/components/ui/button';
import { PageHeader } from '@/components/ui/PageHeader';
import { useApi } from '@/contexts/ApiContext';
import {
  corpusSourceProvider,
  buildExplorerUrl,
  useCorpusSourcesQuery,
  useRefreshCorpusQueries,
  type CorpusEntryDto,
  type CorpusSearchHitDto,
  type CorpusSourceDto,
} from '@/features/corpus';
import {
  openDocumentFile,
  resolveDocumentPath,
  useLibraryDocumentActions,
} from '@/features/files/hooks/useLibraryDocumentActions';
import { useLibraryDocumentsQuery } from '@/features/files/hooks/useLibraryDocumentsQuery';
import { useFileBrowserStore } from '@/features/files/stores/fileBrowserStore';
import { FilePreviewModal } from '@/features/reading/components/FilePreviewModal';
import { fromCorpusEntry, fromDocumentMetadata } from '@/features/reading/model/sourceAdapter';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';
import { type DocumentMetadata, type SortField, type SortOrder } from '@/types/fileBrowser';
import { isSupportedFileType } from '@/utils/fileTypeDetector';
import { handleAsyncEvent } from '@/utils/promiseHandlers';
import { isHttpUrl } from '@/utils/sourcePreview';

import { ContextMenu } from './ContextMenu';
import { CorpusBrowserView } from './CorpusBrowserView';
import { ErrorState } from './EmptyStates';
import { isAbsolutePath } from './fileBrowserHelpers';
import { GridView } from './GridView';
import { LibraryCollectionDialogs } from './LibraryCollectionDialogs';
import { LibraryDeleteDialogs } from './LibraryDeleteDialogs';
import { LibraryRail } from './LibraryRail';
import { LibraryToolbar } from './LibraryToolbar';
import { LibraryViewActions } from './LibraryViewActions';
import { ListView } from './ListView';
import { RenameDialog } from './RenameDialog';
import { SavedSearchNameDialog } from './SavedSearchNameDialog';
import { SelectionBar } from './SelectionBar';
import { TreeView } from './TreeView';
import { TypeFacets } from './TypeFacets';
import { useLibraryCollections } from './useLibraryCollections';
import { useLibraryContentSearch } from './useLibraryContentSearch';
import { useLibraryDeletion } from './useLibraryDeletion';
import { useLibraryDocumentCommands } from './useLibraryDocumentCommands';
import { useLibraryPaletteCommands } from './useLibraryPaletteCommands';
import { useLibraryReadout } from './useLibraryReadout';
import { useLibraryThemes } from './useLibraryThemes';
import { useSavedSearchNameDialog } from './useSavedSearchNameDialog';
import { NeighborhoodPanel } from '../Neighborhood';

export function FileBrowser() {
  const api = useApi();
  const { documents, filteredDocuments, isLoading: isLoadingDocuments, error: documentsError, refreshFiles, collections: customCollections, collectionsError, refreshCollections } = useLibraryDocumentsQuery();
  const viewMode = useFileBrowserStore(state => state.viewMode);
  const setViewMode = useFileBrowserStore(state => state.setViewMode);
  const selectedDocumentIds = useFileBrowserStore(state => state.selectedDocumentIds);
  const selectAll = useFileBrowserStore(state => state.selectAll);
  const clearSelection = useFileBrowserStore(state => state.clearSelection);
  const scope = useFileBrowserStore(state => state.scope);
  const setScope = useFileBrowserStore(state => state.setScope);
  const searchQuery = useFileBrowserStore(state => state.searchQuery);
  const setSearchQuery = useFileBrowserStore(state => state.setSearchQuery);
  const filterByType = useFileBrowserStore(state => state.filterByType);
  const setFilterByType = useFileBrowserStore(state => state.setFilterByType);
  const filterBySource = useFileBrowserStore(state => state.filterBySource);
  const setFilterBySource = useFileBrowserStore(state => state.setFilterBySource);
  const sortField = useFileBrowserStore(state => state.sortField);
  const sortOrder = useFileBrowserStore(state => state.sortOrder);
  const setSortField = useFileBrowserStore(state => state.setSortField);
  const setSortOrder = useFileBrowserStore(state => state.setSortOrder);
  const groupByDate = useFileBrowserStore(state => state.groupByDate);
  const toggleGroupByDate = useFileBrowserStore(state => state.toggleGroupByDate);
  const savedSearches = useFileBrowserStore(state => state.savedSearches);
  const activeSavedSearchId = useFileBrowserStore(state => state.activeSavedSearchId);
  const createSavedSearch = useFileBrowserStore(state => state.createSavedSearch);
  const applySavedSearch = useFileBrowserStore(state => state.applySavedSearch);
  const isContentSearchLoading = useFileBrowserStore(state => state.isContentSearchLoading);
  const contextMenuPosition = useFileBrowserStore(state => state.contextMenuPosition);
  const contextMenuDocument = useFileBrowserStore(state => state.contextMenuDocument);
  const openContextMenu = useFileBrowserStore(state => state.openContextMenu);
  const closeContextMenu = useFileBrowserStore(state => state.closeContextMenu);
  const focusedDocumentId = useFileBrowserStore(state => state.focusedDocumentId);
  const setFocusedDocument = useFileBrowserStore(state => state.setFocusedDocument);
  const isNeighborhoodOpen = useFileBrowserStore(state => state.isNeighborhoodOpen);
  const toggleNeighborhood = useFileBrowserStore(state => state.toggleNeighborhood);

  const [isRailOpen, setIsRailOpen] = useState(true);
  const [previewSource, setPreviewSource] = useState<SourceWithMetadata | null>(null);
  const [previewLocator, setPreviewLocator] = useState<PassageLocator | null>(null);
  const [renameDocument, setRenameDocument] = useState<DocumentMetadata | null>(null);
  const corpusSourcesQuery = useCorpusSourcesQuery();
  const refreshCorpusQueries = useRefreshCorpusQueries();
  const [retryingCorpusSources, setRetryingCorpusSources] = useState<{
    sourceId: string;
    message: string;
  } | null>(null);
  const corpusProviderErrors = useMemo(
    () => corpusSourcesQuery.data?.providerErrors ?? [],
    [corpusSourcesQuery.data?.providerErrors],
  );
  const corpusScopeId = scope.kind === 'corpus' ? scope.sourceId : null;
  const activeCorpusSource = useMemo(
    () =>
      corpusScopeId
        ? (corpusSourcesQuery.data?.sources ?? []).find((source) => source.id === corpusScopeId) ?? null
        : null,
    [corpusScopeId, corpusSourcesQuery.data?.sources],
  );
  const isCorpusScope = corpusScopeId !== null;

  const corpusLoadErrorMessage = useMemo(() => {
    if (!corpusScopeId) return null;
    if (corpusSourcesQuery.isError) {
      return corpusSourcesQuery.error instanceof Error
        ? corpusSourcesQuery.error.message
        : 'Failed to load workspaces.';
    }
    if (corpusProviderErrors.length === 0) return null;
    const sourceProvider = corpusSourceProvider(corpusScopeId);
    const matching = corpusProviderErrors.filter((err) => err.provider === sourceProvider);
    const relevant = matching.length > 0 ? matching : corpusProviderErrors;
    const uniqueMessages = Array.from(new Set(relevant.map((err) => err.message).filter(Boolean)));
    return uniqueMessages.join('; ') || 'Failed to load workspaces.';
  }, [corpusProviderErrors, corpusScopeId, corpusSourcesQuery.error, corpusSourcesQuery.isError]);

  const { isFetching: corpusSourcesFetching, refetch: refetchCorpusSources } = corpusSourcesQuery;
  const handleRetryCorpusSources = useCallback(() => {
    if (!corpusScopeId || corpusSourcesFetching) return;
    const message = corpusLoadErrorMessage ?? 'Failed to load workspaces.';
    setRetryingCorpusSources({ sourceId: corpusScopeId, message });
    void refetchCorpusSources().finally(() => {
      setRetryingCorpusSources((current) =>
        current?.sourceId === corpusScopeId ? null : current,
      );
    });
  }, [corpusLoadErrorMessage, corpusScopeId, corpusSourcesFetching, refetchCorpusSources]);

  useEffect(() => {
    if (
      scope.kind === 'corpus' &&
      corpusSourcesQuery.isSuccess &&
      !activeCorpusSource &&
      corpusProviderErrors.length === 0
    ) {
      setScope({ kind: 'all' });
    }
  }, [activeCorpusSource, corpusProviderErrors.length, corpusSourcesQuery.isSuccess, scope.kind, setScope]);
  const {
    savedSearchNameDialogMode,
    savedSearchNameDialogValue,
    setSavedSearchNameDialogValue,
    openSavedSearchNameDialog,
    closeSavedSearchNameDialog,
    submitSavedSearchNameDialog,
  } = useSavedSearchNameDialog();
  const documentActions = useLibraryDocumentActions();
  const deletion = useLibraryDeletion({ deleteDocuments: documentActions.deleteDocuments, clearSelection });
  const { handleDelete, setPendingBulkDelete } = deletion;
  const {
    spaces,
    isLoadingSpaces,
    isAssigningSpace,
    reindexDocument,
    removeFromIndex,
    handleBulkAssignToSpace,
  } = useLibraryDocumentCommands({ documentActions, selectedDocumentIds, clearSelection });
  const collections = useLibraryCollections({
    documents,
    customCollections,
    scope,
    setScope,
    selectedDocumentIds,
    clearSelection,
    searchQuery,
    setSearchQuery,
    setFilterByType,
    setFilterBySource,
  });
  const {
    activeCollection,
    collectionCounts,
    setCollectionSelection,
    setAddDocumentsCollectionId,
    setRenameCollection,
    setPendingDeleteCollection,
    handleCreateCollection,
    handleRemoveFromCollection,
    handleSnapshotSelection,
  } = collections;

  const navigate = useAppNavigate();

  const documentsById = useMemo(
    () => new Map(documents.map((doc) => [doc.id, doc])),
    [documents]
  );
  const focusedDoc = useMemo(
    () => (focusedDocumentId ? documentsById.get(focusedDocumentId) ?? null : null),
    [documentsById, focusedDocumentId]
  );

  const {
    themesEnabled,
    themes,
    isFindingThemes,
    themeProgress,
    hasRunThemes,
    handleFindThemes,
  } = useLibraryThemes({ documents, scope, setScope });
  const documentsLoaded = documents.length > 0 || (!isLoadingDocuments && !documentsError);
  const { sourceCounts, identity, headerMeta, scopeName } = useLibraryReadout({
    documents,
    documentsLoaded,
    customCollections,
    scope,
    filterBySource,
    themes,
  });

  const { activeFilter } = useLibraryContentSearch(
    documents,
    isCorpusScope ? '' : searchQuery,
    filterByType,
  );

  const handleOpenInExplorer = useCallback(
    (rootPath: string, entryPath?: string, line?: number | null) => {
      navigate(buildExplorerUrl(rootPath, entryPath, line));
    },
    [navigate],
  );

  const openTokenRef = useRef(0);

  const handleCorpusEntryOpen = useCallback(
    (source: CorpusSourceDto, entry: CorpusEntryDto, hit?: CorpusSearchHitDto) => {
      openTokenRef.current += 1;
      const target = fromCorpusEntry(source, entry, hit);
      setPreviewSource(target.source);
      setPreviewLocator(target.locator);
    },
    [],
  );

  const handleClosePreview = useCallback(() => {
    openTokenRef.current += 1;
    setPreviewSource(null);
    setPreviewLocator(null);
  }, []);

  const handleFileOpen = useCallback(async (doc: DocumentMetadata) => {
    const token = ++openTokenRef.current;
    setFocusedDocument(doc.id);
    setPreviewLocator(null);

    if (doc.web) {
      setPreviewSource(fromDocumentMetadata(doc).source);
      return;
    }

    if (isSupportedFileType(doc.filePath)) {
      const { source } = fromDocumentMetadata(doc);
      if (!isHttpUrl(doc.filePath) && !isAbsolutePath(doc.filePath)) {
        const resolvedPath = await resolveDocumentPath(doc, api);
        if (openTokenRef.current !== token) return;
        if (resolvedPath) {
          setPreviewSource({ ...source, filePath: resolvedPath });
          return;
        }
        if (doc.id) {
          setPreviewSource(source);
          return;
        }
        toast.error('Failed to resolve file path', { message: 'No file path for this document.' });
        return;
      }

      setPreviewSource(source);
      return;
    }

    const openById = await openDocumentFile(doc.id, api);
    if (openTokenRef.current !== token) return;
    if (!openById.ok) {
      toast.error('Failed to open file', { message: openById.error });
    }
  }, [api, setFocusedDocument]);

  const askAbout = useCallback(
    (doc: DocumentMetadata) => {
      navigate(`/chat?${new URLSearchParams({ new: '1', documentId: doc.id }).toString()}`);
    },
    [navigate]
  );


  const openConversation = useCallback(
    (conversationId: string) => {
      navigate(`/chat?${new URLSearchParams({ conversationId }).toString()}`);
    },
    [navigate]
  );

  const openDocumentById = useCallback(
    (documentId: string) => {
      const doc = documentsById.get(documentId);
      if (doc) void handleFileOpen(doc);
    },
    [documentsById, handleFileOpen]
  );

  useLibraryPaletteCommands({
    focusedDoc,
    askAbout,
    reindexDocument,
    removeFromIndex,
    isNeighborhoodOpen,
    toggleNeighborhood,
    hasRunThemes,
    themesEnabled,
    isFindingThemes,
    handleFindThemes,
  });

  const handleContextMenu = useCallback(
    (event: React.MouseEvent, doc: DocumentMetadata) => {
      event.preventDefault();
      const rect = event.currentTarget.getBoundingClientRect();
      openContextMenu({
        x: event.clientX || rect.left,
        y: event.clientY || rect.bottom,
      }, doc);
    },
    [openContextMenu]
  );

  const handleRefresh = useCallback(async () => {
    if (scope.kind === 'corpus') {
      await refreshCorpusQueries(scope.sourceId);
      return;
    }
    await refreshFiles();
  }, [refreshCorpusQueries, refreshFiles, scope]);

  const handleAddFolder = useCallback(() => {
    navigate('/ingest');
  }, [navigate]);

  const handleSortChange = useCallback((field: SortField, order: SortOrder) => {
    setSortField(field);
    setSortOrder(order);
  }, [setSortField, setSortOrder]);

  const handleCreateSavedSearch = useCallback((name: string) => {
    const hasCriteria = Boolean(searchQuery.trim()) || Boolean(activeFilter) || filterBySource !== 'all';
    if (!hasCriteria) {
      toast.warning('Nothing to save', { message: 'Search or filter first.' });
      return;
    }

    const searchId = createSavedSearch(name);
    if (!searchId) {
      toast.warning('Saved search not created', { message: 'That name is already in use.' });
    }
  }, [activeFilter, createSavedSearch, filterBySource, searchQuery]);


  const handleRename = useCallback((doc: DocumentMetadata) => {
    setRenameDocument(doc);
  }, []);

  const handleRenameSuccess = useCallback(async () => {
    await refreshFiles();
  }, [refreshFiles]);

  const viewProps = {
    onFileOpen: handleAsyncEvent(handleFileOpen),
    onContextMenu: handleContextMenu,
    onRename: handleRename,
    onDelete: handleAsyncEvent(handleDelete),
    onAddFolder: handleAddFolder,
  };

  const showNeighborhood =
    !isCorpusScope && isNeighborhoodOpen && Boolean(focusedDoc);

  return (
    <main className="flex h-full overflow-hidden bg-bg">
      {isRailOpen ? (
        <LibraryRail
          scope={scope}
          onScopeChange={setScope}
          onOpenInExplorer={handleOpenInExplorer}
          collections={customCollections}
          onCreateCollection={handleAsyncEvent(handleCreateCollection)}
          onRenameCollection={setRenameCollection}
          onDeleteCollection={setPendingDeleteCollection}
          collectionCounts={collectionCounts}
          savedSearches={savedSearches}
          activeSavedSearchId={activeSavedSearchId}
          onApplySavedSearch={applySavedSearch}
          onRenameSavedSearch={(searchId, name) =>
            openSavedSearchNameDialog('rename', name, searchId)
          }
          onCreateSavedSearch={handleCreateSavedSearch}
          themes={themes}
          themesEnabled={themesEnabled}
          hasRunThemes={hasRunThemes}
          isFindingThemes={isFindingThemes}
          themeProgress={themeProgress}
          onFindThemes={handleFindThemes}
        />
      ) : null}

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <div
          className={`mx-auto flex min-h-0 w-full flex-1 flex-col px-8 pb-8 pt-8 ${
            showNeighborhood ? 'max-w-[1280px]' : 'max-w-[1040px]'
          }`}
        >
          <PageHeader
            title="Library"
            meta={headerMeta}
            actions={
              <LibraryViewActions
                viewMode={isCorpusScope && viewMode === 'grid' ? 'list' : viewMode}
                setViewMode={setViewMode}
                isNeighborhoodOpen={isNeighborhoodOpen}
                focusedDocumentId={focusedDocumentId}
                toggleNeighborhood={toggleNeighborhood}
                handleRefresh={handleRefresh}
                showGridOption={!isCorpusScope}
                showNeighborhoodToggle={
                  activeCorpusSource ? activeCorpusSource.capabilities.supportsNeighborhood : !isCorpusScope
                }
              />
            }
          />

          <LibraryToolbar
            isRailOpen={isRailOpen}
            onToggleRail={() => setIsRailOpen((open) => !open)}
            searchQuery={searchQuery}
            onSearchQueryChange={setSearchQuery}
            isContentSearchLoading={!isCorpusScope && isContentSearchLoading}
            sourceCounts={documentsLoaded ? sourceCounts : null}
            filterBySource={filterBySource}
            onFilterBySourceChange={setFilterBySource}
            sortField={sortField}
            sortOrder={sortOrder}
            onSortChange={handleSortChange}
            groupByDate={groupByDate}
            onToggleGroupByDate={toggleGroupByDate}
            showSearch={activeCorpusSource ? activeCorpusSource.capabilities.searchable : true}
            showSourceTabs={activeCorpusSource ? activeCorpusSource.capabilities.hasWebItems : !isCorpusScope}
            showSort={!isCorpusScope}
            showGroupByDate={!isCorpusScope}
            searchPlaceholder={activeCorpusSource ? `Search ${activeCorpusSource.name}` : 'Search files'}
          />

          {!isCorpusScope && collectionsError ? (
            <div role="alert" className="mb-3 flex items-center justify-between rounded-lg border border-danger/30 bg-danger-muted/60 px-3 py-2 text-sm text-danger-fg">
              <span>Your collections could not be loaded: {collectionsError}</span>
              <button type="button" className="underline" onClick={() => { void refreshCollections(); }}>Retry</button>
            </div>
          ) : null}

          {isCorpusScope ? (
            activeCorpusSource ? (
              <CorpusBrowserView
                key={activeCorpusSource.id}
                source={activeCorpusSource}
                viewMode={viewMode}
                searchQuery={searchQuery}
                onEntryOpen={handleCorpusEntryOpen}
                onOpenInExplorer={handleOpenInExplorer}
              />
            ) : corpusSourcesQuery.isPending ? (
              retryingCorpusSources?.sourceId === corpusScopeId ? (
                <ErrorState
                  message={retryingCorpusSources.message}
                  onRetry={handleRetryCorpusSources}
                  isRetrying
                />
              ) : (
                <FileBrowserSkeleton view="list" count={8} />
              )
            ) : corpusLoadErrorMessage !== null ? (
              <ErrorState
                message={corpusLoadErrorMessage}
                onRetry={handleRetryCorpusSources}
                isRetrying={
                  retryingCorpusSources?.sourceId === corpusScopeId ||
                  corpusSourcesQuery.isRefetching
                }
              />
            ) : null
          ) : (
            <div className="flex min-h-0 min-w-0 flex-1 flex-col">
              <div className="flex items-baseline gap-2 pb-2.5">
                <h2 className="min-w-0 truncate font-sans text-md font-semibold tracking-[-0.015em] text-text-primary">{scopeName}</h2>
                {/* The page header counts the whole library; this counts what a scope, filter or search leaves of it. */}
                {filteredDocuments.length !== documents.length ? (
                  <span className="text-xs font-medium tabular-nums text-text-muted">
                    {filteredDocuments.length.toLocaleString()}
                  </span>
                ) : null}
                {activeCollection?.kind === 'manual' ? (
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => setAddDocumentsCollectionId(activeCollection.id)}
                    className="ml-auto shrink-0"
                  >
                    Add documents
                  </Button>
                ) : null}
              </div>
              <TypeFacets
                buckets={identity.buckets}
                activeType={filterByType}
                onSelect={setFilterByType}
              />

              {selectedDocumentIds.size > 0 ? (
                <SelectionBar
                  selectedCount={selectedDocumentIds.size}
                  spaces={spaces}
                  isLoadingSpaces={isLoadingSpaces}
                  isAssigningSpace={isAssigningSpace}
                  onAssignToSpace={handleAsyncEvent(handleBulkAssignToSpace)}
                  onAddToCollection={() => setCollectionSelection(Array.from(selectedDocumentIds))}
                  onRemoveFromCollection={activeCollection?.kind === 'manual' && activeCollection.documentIds.some(id => selectedDocumentIds.has(id))
                    ? handleAsyncEvent(() => handleRemoveFromCollection(Array.from(selectedDocumentIds))) : undefined}
                  onSnapshot={handleAsyncEvent(handleSnapshotSelection)}
                  onDelete={() =>
                    setPendingBulkDelete({
                      ids: Array.from(selectedDocumentIds),
                      count: selectedDocumentIds.size,
                    })
                  }
                  onSelectAll={() => selectAll(filteredDocuments.map((doc) => doc.id))}
                  onClear={clearSelection}
                />
              ) : null}

              <div className="flex min-h-0 flex-1 flex-col">
                {activeCollection && collectionCounts.get(activeCollection.id) === 0 ? (
                  <div className="rounded-xl border border-border-subtle bg-surface p-6">
                    <EmptyState
                      title="This collection is empty."
                      description={activeCollection.kind === 'manual' ? 'Add documents from your Library to get started.' : 'The documents in this snapshot are no longer in your Library.'}
                      action={activeCollection.kind === 'manual' ? { label: 'Choose documents', onClick: () => setAddDocumentsCollectionId(activeCollection.id) } : undefined}
                    />
                  </div>
                ) : <>
                {viewMode === 'tree' && <TreeView {...viewProps} />}
                {viewMode === 'list' && <ListView {...viewProps} />}
                {viewMode === 'grid' && (
                  <GridView
                    onFileOpen={viewProps.onFileOpen}
                    onContextMenu={viewProps.onContextMenu}
                    onAddFolder={viewProps.onAddFolder}
                  />
                )}
                </>}
              </div>
            </div>
          )}
        </div>
      </div>

      {showNeighborhood && focusedDoc ? (
        <NeighborhoodPanel
          documentId={focusedDoc.id}
          documentTitle={focusedDoc.fileName}
          documentsById={documentsById}
          onOpenDocument={openDocumentById}
          onOpenConversation={openConversation}
          onClose={toggleNeighborhood}
        />
      ) : null}

      {!isCorpusScope && contextMenuPosition && contextMenuDocument && (
        <ContextMenu
          doc={contextMenuDocument}
          position={contextMenuPosition}
          onClose={closeContextMenu}
          onViewInRecall={(doc) => {
            void handleFileOpen(doc);
          }}
          onRename={handleRename}
          onDelete={handleAsyncEvent(handleDelete)}
          onAddToCollection={doc => setCollectionSelection([doc.id])}
          onRemoveFromCollection={activeCollection?.kind === 'manual' && activeCollection.documentIds.includes(contextMenuDocument.id)
            ? handleAsyncEvent(doc => handleRemoveFromCollection([doc.id])) : undefined}
        />
      )}

      {renameDocument && (
        <RenameDialog
          document={renameDocument}
          onClose={() => setRenameDocument(null)}
          onSuccess={handleAsyncEvent(handleRenameSuccess)}
        />
      )}

      <SavedSearchNameDialog
        open={savedSearchNameDialogMode !== null}
        mode={savedSearchNameDialogMode}
        value={savedSearchNameDialogValue}
        onChangeValue={setSavedSearchNameDialogValue}
        onClose={closeSavedSearchNameDialog}
        onSubmit={submitSavedSearchNameDialog}
      />

      <FilePreviewModal
        isOpen={previewSource !== null}
        onClose={handleClosePreview}
        source={previewSource}
        initialLocator={previewLocator}
      />

      <LibraryCollectionDialogs collections={collections} documents={documents} />

      <LibraryDeleteDialogs deletion={deletion} />
    </main>
  );
}
