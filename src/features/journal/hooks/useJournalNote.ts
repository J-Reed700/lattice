import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { createNoteSaveQueue } from '@/features/journal/api/noteSaveQueue';
import {
  WORKSPACE_NOTES_QUERY_KEY,
  workspaceNotesQueryOptions,
} from '@/features/journal/api/queries';
import { isConflict } from '@/lib/apiResult';
import { registerPendingSave } from '@/lib/pendingSaves';
import type { WorkspaceNote } from '@/types/api/dailyNotes';
import { unwrapApiResult } from '@/types/api/result';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

function nowIso(): string {
  return new Date().toISOString();
}

/** Title given to a journal's first page by earlier builds; shown as untitled. */
export function defaultJournalTitle(spaceName: string): string {
  return `Journal · ${spaceName}`;
}

function storageKeyFor(spaceId: string): string {
  return `journal.noteBySpace.${spaceId}`;
}

/**
 * Which page this journal was last on. A remembered selection is a UI
 * preference, not state the backend reads, so localStorage is the right home.
 */
export function rememberedJournalPageId(spaceId: string): string | null {
  try {
    return localStorage.getItem(storageKeyFor(spaceId))?.trim() || null;
  } catch {
    return null;
  }
}

function rememberNoteId(spaceId: string, noteId: string): void {
  try {
    localStorage.setItem(storageKeyFor(spaceId), noteId);
  } catch {
    // Ignore localStorage failures in constrained environments.
  }
}

function timestamp(value: string): number {
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : 0;
}

/** Most recently updated first, with a total tie-break so it never reshuffles. */
function sortPages(notes: WorkspaceNote[]): WorkspaceNote[] {
  return [...notes].sort((a, b) => {
    const delta = timestamp(b.updatedAt) - timestamp(a.updatedAt);
    if (delta !== 0) return delta;
    return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
  });
}

export interface UseJournalNoteResult {
  activeNote: WorkspaceNote | null;
  /** Every page in the workspace, most recently updated first. */
  pages: WorkspaceNote[];
  isLoadingNote: boolean;
  loadError: string | null;
  saveError: string | null;
  hasPendingChanges: boolean;
  isSavingNow: boolean;
  updateNote: (updater: (note: WorkspaceNote) => WorkspaceNote) => void;
  saveNow: () => Promise<boolean>;
  deleteActiveNote: () => Promise<boolean>;
  /** Opens a page, flushing any unsaved edits on the one being left. */
  selectPage: (noteId: string) => Promise<void>;
  /** Creates a page and opens it. */
  createPage: (title: string) => Promise<WorkspaceNote | null>;
  /** Renames any page, open or not. */
  renamePage: (noteId: string, title: string) => Promise<boolean>;
  /** Deletes any page. Deleting the open one opens the next most recent. */
  deletePage: (noteId: string) => Promise<boolean>;
  /** Re-reads the page list (after a synthesis writes one, say). */
  refreshPages: () => Promise<WorkspaceNote[]>;
}

const DEBOUNCE_MS = 450;

/** What a page is called until its writer names it. */
export const UNTITLED_PAGE = 'Untitled page';

/**
 * Deduplicates concurrent empty-journal bootstrap creations per API instance
 * and space ID (e.g. React StrictMode double-mount or rapid prop updates).
 */
const bootstrapCreatesByApi = new WeakMap<object, Map<string, Promise<WorkspaceNote>>>();

function getOrCreateBootstrapNote(
  api: ReturnType<typeof useApi>,
  journalSpaceId: string,
): Promise<WorkspaceNote> {
  let bySpace = bootstrapCreatesByApi.get(api);
  if (!bySpace) {
    bySpace = new Map();
    bootstrapCreatesByApi.set(api, bySpace);
  }
  const existing = bySpace.get(journalSpaceId);
  if (existing) return existing;
  const created = api
    .createWorkspaceNote(UNTITLED_PAGE, journalSpaceId)
    .then(unwrapApiResult)
    .finally(() => {
      if (bySpace.get(journalSpaceId) === created) {
        bySpace.delete(journalSpaceId);
      }
    });
  bySpace.set(journalSpaceId, created);
  return created;
}

/**
 * Owns the per-journal notebook WorkspaceNote lifecycle: load, debounced
 * autosave, flush on unload.
 */
export function useJournalNote(options: {
  journalSpaceId: string | null;
  journalName: string | null;
  /** A page to open on arrival (`?noteId=…`). Applied once, then the user owns
   *  the selection — the same rule the reference inbox follows. */
  requestedNoteId?: string | null;
}): UseJournalNoteResult {
  const api = useApi();
  const { journalSpaceId, journalName, requestedNoteId = null } = options;

  const [activeNote, setActiveNote] = useState<WorkspaceNote | null>(null);
  const [isLoadingNote, setIsLoadingNote] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [hasPendingChanges, setHasPendingChanges] = useState(false);
  const [isSavingNow, setIsSavingNow] = useState(false);

  const noteRef = useRef<WorkspaceNote | null>(null);
  const activeNoteSpaceIdRef = useRef<string | null>(null);
  const currentSpaceIdRef = useRef<string | null>(journalSpaceId);
  currentSpaceIdRef.current = journalSpaceId;
  const pagesRef = useRef<WorkspaceNote[]>([]);
  const persistTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const dirtyRef = useRef<boolean>(false);
  const appliedRequestRef = useRef<string | null>(null);
  const selectionSeqRef = useRef<number>(0);
  const deletedIdsRef = useRef<Set<string>>(new Set());

  const saveQueueRef = useRef<Promise<boolean>>(Promise.resolve(true));
  const persistQueue = useRef(createNoteSaveQueue(api));
  const queryClient = useQueryClient();
  const pagesQuery = useQuery({
    ...workspaceNotesQueryOptions(journalSpaceId ?? undefined, api),
    enabled: Boolean(journalSpaceId),
  });
  const pages = useMemo(
    () => sortPages(pagesQuery.data ?? []),
    [pagesQuery.data],
  );
  pagesRef.current = pages;
  const setPagesForSpace = useCallback(
    (
      targetSpaceId: string | null | undefined,
      update: WorkspaceNote[] | ((current: WorkspaceNote[]) => WorkspaceNote[]),
    ) => {
      queryClient.setQueryData<WorkspaceNote[]>(
        workspaceNotesQueryOptions(targetSpaceId ?? undefined, api).queryKey,
        (current) => {
          const next =
            typeof update === 'function' ? update(current ?? []) : update;
          if ((targetSpaceId ?? null) === currentSpaceIdRef.current) {
            pagesRef.current = next;
          }
          return next;
        },
      );
    },
    [api, queryClient],
  );

  // Refresh clean editors after a capture elsewhere; an unsaved draft keeps its
  // original revision so the backend can detect a conflicting external write.
  useEffect(() => {
    const current = noteRef.current;
    if (!current || dirtyRef.current || activeNoteSpaceIdRef.current !== journalSpaceId) return;
    const fresh = pages.find((page) => page.id === current.id);
    if (fresh && fresh.revision > current.revision) {
      noteRef.current = fresh;
      setActiveNote(fresh);
    }
  }, [journalSpaceId, pages]);

  const clearPersistTimer = useCallback(() => {
    if (persistTimerRef.current) {
      clearTimeout(persistTimerRef.current);
      persistTimerRef.current = null;
    }
  }, []);

  const drainSaveQueue = useCallback(async (): Promise<void> => {
    let pending = saveQueueRef.current;
    await pending;
    while (saveQueueRef.current !== pending) {
      pending = saveQueueRef.current;
      await pending;
    }
  }, []);

  const persistNote = useCallback(
    async (note: WorkspaceNote, sourceSpaceId?: string | null): Promise<boolean> => {
      // Capture the source space before enqueueing so a space switch cannot
      // write this note into the newly selected space's cache.
      const targetSpaceId =
        sourceSpaceId !== undefined
          ? sourceSpaceId
          : (activeNoteSpaceIdRef.current ?? note.journalId ?? currentSpaceIdRef.current);
      const write = async (): Promise<boolean> => {
        const saved = await persistQueue.current(note);
        const result = { data: saved };
        // A response acknowledges only the snapshot sent. Typing while IPC is
        // pending must remain dirty and must never be replaced by that response.
        if (noteRef.current === note) {
          setSaveError(null);
          dirtyRef.current = false;
          setHasPendingChanges(false);
          setActiveNote(result.data);
          noteRef.current = result.data;
        }
        // Keep the sidebar's page list honest: a save moves the page to the top of
        // "most recently updated" and may have renamed it, unless it was deleted.
        if (!deletedIdsRef.current.has(result.data.id)) {
          setPagesForSpace(targetSpaceId, (current) =>
            sortPages(
              current.some((page) => page.id === result.data.id)
                ? current.map((page) =>
                    page.id === result.data.id ? result.data : page,
                  )
                : [...current, result.data],
            ),
          );
        }
        await queryClient.invalidateQueries({
          queryKey: WORKSPACE_NOTES_QUERY_KEY,
        });
        return true;
      };
      // Serialize writes so an older request cannot land after a newer one.
      const queued = saveQueueRef.current
        .then(write, write)
        .catch((error: unknown) => {
          setSaveError(
            isConflict(error)
              ? 'This page changed outside this editor. Your unsaved draft is preserved — copy or reload before saving.'
              : error instanceof Error
                ? error.message
                : 'Could not save this page.',
          );
          return false;
        });
      saveQueueRef.current = queued;
      return queued;
    },
    [queryClient, setPagesForSpace],
  );

  const saveNow = useCallback(async (sourceSpaceId?: string | null): Promise<boolean> => {
    if (!dirtyRef.current || !noteRef.current) return true;
    const targetSpaceId =
      sourceSpaceId !== undefined
        ? sourceSpaceId
        : (activeNoteSpaceIdRef.current ?? noteRef.current.journalId ?? currentSpaceIdRef.current);
    setIsSavingNow(true);
    clearPersistTimer();
    try {
      while (dirtyRef.current && noteRef.current) {
        if (!(await persistNote(noteRef.current, targetSpaceId))) return false;
      }
      return true;
    } finally {
      clearPersistTimer();
      setIsSavingNow(false);
    }
  }, [clearPersistTimer, persistNote]);

  useEffect(() => registerPendingSave(() => saveNow()), [saveNow]);

  const updateNote = useCallback(
    (updater: (note: WorkspaceNote) => WorkspaceNote) => {
      const current = noteRef.current;
      if (!current) return;
      const noteSpaceId = activeNoteSpaceIdRef.current ?? current.journalId ?? currentSpaceIdRef.current;
      const updated = { ...updater(current), updatedAt: nowIso() };
      noteRef.current = updated;
      setActiveNote(updated);

      dirtyRef.current = true;
      setHasPendingChanges(true);

      if (persistTimerRef.current) {
        clearTimeout(persistTimerRef.current);
      }
      persistTimerRef.current = setTimeout(handleAsyncEvent(async () => {
        persistTimerRef.current = null;
        const latest = noteRef.current;
        if (!latest || activeNoteSpaceIdRef.current !== noteSpaceId) return;
        await persistNote(latest, noteSpaceId);
      }), DEBOUNCE_MS);
    },
    [persistNote],
  );

  useEffect(() => {
    let cancelled = false;
    selectionSeqRef.current += 1;

    const load = async () => {
      // Renaming or changing journal scope can retrigger this effect while
      // the current editor still owns a draft. Capture the source space before
      // flushing so the write updates space A's cache, never space B's.
      const sourceSpaceId = activeNoteSpaceIdRef.current;
      const isSpaceSwitch = sourceSpaceId !== journalSpaceId;
      if (dirtyRef.current && noteRef.current) {
        const saved = await saveNow(sourceSpaceId);
        // Stay on the current draft when saving fails within the same space,
        // but never leave the user stuck on space A's note after switching to B.
        if (!saved && !isSpaceSwitch) return;
      }
      if (cancelled) return;
      if (!journalSpaceId) {
        setActiveNote(null);
        noteRef.current = null;
        activeNoteSpaceIdRef.current = null;
        dirtyRef.current = false;
        setHasPendingChanges(false);
        setIsLoadingNote(false);
        return;
      }

      setIsLoadingNote(true);
      setLoadError(null);

      const allPages = sortPages(
        await queryClient.fetchQuery(
          workspaceNotesQueryOptions(journalSpaceId, api),
        ),
      );
      if (cancelled) return;

      let target: WorkspaceNote | null = null;

      // A deep link ("open the page the synthesis just wrote") wins, once.
      if (requestedNoteId && requestedNoteId !== appliedRequestRef.current) {
        const requested =
          allPages.find((n) => n.id === requestedNoteId) ?? null;
        if (requested) {
          appliedRequestRef.current = requestedNoteId;
          target = requested;
        }
      }

      const storedNoteId = rememberedJournalPageId(journalSpaceId);
      if (!target && storedNoteId) {
        target = allPages.find((n) => n.id === storedNoteId) ?? null;
      }

      if (!target && journalName) {
        const expected = defaultJournalTitle(journalName);
        target = allPages.find((n) => n.title.trim() === expected) ?? null;
      }

      // A journal with pages never needs another made for it: renaming the
      // journal, or its first page, used to mint a fresh "Journal · …" page here.
      if (!target && allPages.length > 0) {
        target = allPages[0];
      }

      if (!target) {
        target = await getOrCreateBootstrapNote(api, journalSpaceId);
        await queryClient.invalidateQueries({
          queryKey: WORKSPACE_NOTES_QUERY_KEY,
        });
        if (cancelled) return;
      }

      rememberNoteId(journalSpaceId, target.id);

      setActiveNote(target);
      noteRef.current = target;
      activeNoteSpaceIdRef.current = journalSpaceId;
      dirtyRef.current = false;
      setHasPendingChanges(false);
      setIsLoadingNote(false);
    };

    void load().catch((error: unknown) => {
      if (cancelled) return;
      setLoadError(
        error instanceof Error ? error.message : 'Could not load this journal.',
      );
      setIsLoadingNote(false);
    });

    return () => {
      cancelled = true;
      selectionSeqRef.current += 1;
    };
  }, [journalSpaceId, journalName, requestedNoteId, saveNow, queryClient, api]);

  useEffect(() => {
    const flush = () => {
      if (dirtyRef.current && noteRef.current) {
        void persistNote(noteRef.current, activeNoteSpaceIdRef.current);
      }
    };
    const onVisibility = () => {
      if (document.visibilityState === 'hidden') flush();
    };
    const beforeUnload = (event: BeforeUnloadEvent) => {
      if (!dirtyRef.current) return;
      event.preventDefault();
      event.returnValue = '';
      flush();
    };
    window.addEventListener('beforeunload', beforeUnload);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('beforeunload', beforeUnload);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [persistNote]);

  useEffect(
    () => () => {
      if (dirtyRef.current && noteRef.current) {
        void persistNote(noteRef.current, activeNoteSpaceIdRef.current);
      }
      clearPersistTimer();
    },
    [clearPersistTimer, persistNote],
  );

  const refreshPages = useCallback(async (): Promise<WorkspaceNote[]> => {
    if (!journalSpaceId) return pagesRef.current;
    try {
      return sortPages(
        await queryClient.fetchQuery({
          ...workspaceNotesQueryOptions(journalSpaceId, api),
          staleTime: 0,
        }),
      );
    } catch (error) {
      setLoadError(
        error instanceof Error
          ? error.message
          : 'Could not refresh this journal.',
      );
      return pagesRef.current;
    }
  }, [api, journalSpaceId, queryClient]);

  /** Makes `note` the page being edited, remembering it for this journal. */
  const openPage = useCallback(
    (note: WorkspaceNote) => {
      selectionSeqRef.current += 1;
      if (journalSpaceId) rememberNoteId(journalSpaceId, note.id);
      clearPersistTimer();
      setActiveNote(note);
      noteRef.current = note;
      activeNoteSpaceIdRef.current = journalSpaceId;
      dirtyRef.current = false;
      setHasPendingChanges(false);
      setSaveError(null);
    },
    [clearPersistTimer, journalSpaceId],
  );

  const selectPage = useCallback(
    async (noteId: string): Promise<void> => {
      if (noteRef.current?.id === noteId) return;
      const requestSeq = ++selectionSeqRef.current;
      // Leaving a page must not drop its unsaved edits.
      if (!(await saveNow())) return;
      if (selectionSeqRef.current !== requestSeq) return;
      // The page may have been written since it was listed (a synthesis, a
      // capture), so read it fresh rather than trusting the cached copy.
      const fresh = await refreshPages();
      if (selectionSeqRef.current !== requestSeq) return;
      const target = fresh.find((page) => page.id === noteId) ?? null;
      if (!target) {
        setSaveError('That page is no longer here.');
        return;
      }
      if (!(await saveNow())) return;
      if (selectionSeqRef.current !== requestSeq) return;
      openPage(target);
    },
    [openPage, refreshPages, saveNow],
  );

  const createPage = useCallback(
    async (title: string): Promise<WorkspaceNote | null> => {
      const targetSpaceId = journalSpaceId;
      if (!(await saveNow(targetSpaceId))) return null;
      const created = await api.createWorkspaceNote(
        title,
        targetSpaceId ?? undefined,
      );
      if (!created.ok) {
        setSaveError(created.error);
        return null;
      }
      setPagesForSpace(targetSpaceId, (current) =>
        sortPages([...current, created.data]),
      );
      if (!(await saveNow(targetSpaceId))) return null;
      if (currentSpaceIdRef.current === targetSpaceId) {
        openPage(created.data);
      }
      await queryClient.invalidateQueries({
        queryKey: WORKSPACE_NOTES_QUERY_KEY,
      });
      return created.data;
    },
    [saveNow, api, journalSpaceId, setPagesForSpace, openPage, queryClient],
  );

  const renamePage = useCallback(
    async (noteId: string, title: string): Promise<boolean> => {
      const targetSpaceId = journalSpaceId;
      const next = title.trim() || UNTITLED_PAGE;
      if (noteRef.current?.id === noteId) {
        if (noteRef.current.title === next) return true;
        updateNote((note) => ({ ...note, title: next }));
        return saveNow(targetSpaceId);
      }
      const page = pagesRef.current.find(
        (candidate) => candidate.id === noteId,
      );
      if (!page) return false;
      if (page.title === next) return true;
      const result = await api.updateWorkspaceNote({
        ...page,
        title: next,
      });
      if (!result.ok) {
        setSaveError(result.error);
        return false;
      }
      setPagesForSpace(targetSpaceId, (current) =>
        sortPages(
          current.map((candidate) =>
            candidate.id === noteId ? result.data : candidate,
          ),
        ),
      );
      await queryClient.invalidateQueries({
        queryKey: WORKSPACE_NOTES_QUERY_KEY,
      });
      return true;
    },
    [api, journalSpaceId, setPagesForSpace, queryClient, updateNote, saveNow],
  );

  const deletePage = useCallback(
    async (noteId: string): Promise<boolean> => {
      const targetSpaceId = journalSpaceId;
      const wasOpen = noteRef.current?.id === noteId;
      if (wasOpen) {
        selectionSeqRef.current += 1;
        clearPersistTimer();
      }
      // Drain any in-flight save before deleting so an older write cannot
      // resolve after deletion and re-insert the deleted page into cache.
      await drainSaveQueue();
      const result = await api.deleteWorkspaceNote(noteId);
      if (!result.ok) {
        setSaveError(result.error);
        return false;
      }
      deletedIdsRef.current.add(noteId);
      let remaining: WorkspaceNote[] = [];
      setPagesForSpace(targetSpaceId, (current) => {
        remaining = current.filter((page) => page.id !== noteId);
        return remaining;
      });
      if (wasOpen && currentSpaceIdRef.current === targetSpaceId) {
        dirtyRef.current = false;
        setHasPendingChanges(false);
        const next = remaining[0] ?? null;
        if (next) {
          openPage(next);
        } else {
          setActiveNote(null);
          noteRef.current = null;
          activeNoteSpaceIdRef.current = null;
        }
      }
      await queryClient.invalidateQueries({
        queryKey: WORKSPACE_NOTES_QUERY_KEY,
      });
      return true;
    },
    [api, clearPersistTimer, drainSaveQueue, journalSpaceId, openPage, queryClient, setPagesForSpace],
  );

  const deleteActiveNote = useCallback(async (): Promise<boolean> => {
    const current = noteRef.current;
    if (!current) return false;
    const targetSpaceId = activeNoteSpaceIdRef.current ?? journalSpaceId;
    selectionSeqRef.current += 1;
    clearPersistTimer();
    await drainSaveQueue();
    const result = await api.deleteWorkspaceNote(current.id);
    if (!result.ok) {
      setSaveError(result.error);
      return false;
    }
    deletedIdsRef.current.add(current.id);
    if (noteRef.current?.id === current.id) {
      dirtyRef.current = false;
      setHasPendingChanges(false);
      setActiveNote(null);
      noteRef.current = null;
      activeNoteSpaceIdRef.current = null;
    }
    setPagesForSpace(targetSpaceId, (items) =>
      items.filter((page) => page.id !== current.id),
    );
    await queryClient.invalidateQueries({
      queryKey: WORKSPACE_NOTES_QUERY_KEY,
    });
    return true;
  }, [api, clearPersistTimer, drainSaveQueue, journalSpaceId, queryClient, setPagesForSpace]);

  return {
    activeNote,
    pages,
    isLoadingNote,
    loadError,
    saveError,
    hasPendingChanges,
    isSavingNow,
    updateNote,
    saveNow,
    deleteActiveNote,
    selectPage,
    createPage,
    renamePage,
    deletePage,
    refreshPages,
  };
}
