import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { PanelRight, PanelRightClose } from 'lucide-react';

import { TiptapEditor, type SelectionAction } from '@/components/TiptapEditor';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import { EntryActionRail } from '@/features/journal/components/EntryActionRail';
import { EntryFromConversation } from '@/features/journal/components/EntryFromConversation';
import { EntryHeader } from '@/features/journal/components/EntryHeader';
import { EntryHighlightsStrip } from '@/features/journal/components/EntryHighlightsStrip';
import { JournalContextRail } from '@/features/journal/components/JournalContextRail';
import { JournalFormattingPill } from '@/features/journal/components/JournalFormattingPill';
import type { SynthesisScope, WeekCandidateCounts } from '@/features/journal/components/SynthesizePopover';
import type { JournalEntrySummary } from '@/features/journal/hooks/useJournalEntries';
import type { JournalSourceSummary } from '@/features/journal/hooks/useJournalSources';
import { journalCitationMap, toJournalCitationSource } from '@/features/journal/model/journalCitationSources';
import { CitationHoverCard, type CitationHover } from '@/features/reading/components/CitationHoverCard';
import { FilePreviewModal } from '@/features/reading/components/FilePreviewModal';
import { SourceCitations } from '@/features/reading/components/SourceCitations';
import { fromDocumentMetadata } from '@/features/reading/model/sourceAdapter';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { useMediaQuery } from '@/hooks/useMediaQuery';
import { cn } from '@/lib/utils';
import { locatorFromSource } from '@/shared/sources/passageLocator';
import type { SnapshotMessage, WorkspaceNote } from '@/types/api/dailyNotes';
import type { SourceWithMetadata } from '@/types/conversation';

import type { Editor } from '@tiptap/react';

import './journal-editor.css';

interface EntryEditorProps {
  activeNote: WorkspaceNote | null;
  isLoadingNote: boolean;
  loadError: string | null;
  saveError: string | null;
  hasPendingChanges: boolean;
  isSaving: boolean;
  onSaveNow: () => void;
  onUpdateNoteContent: (content: string) => void;
  onAddHighlight: (text: string) => void;
  onRemoveHighlight: (highlightId: string) => void;
  pinnedHighlightIds: Set<string>;
  onTogglePinnedHighlight: (highlightId: string) => void;
  journalName: string;
  /** Title of the page being edited, so the reader knows which one it is. */
  pageTitle: string | null;
  /** True when that title is just this journal's default page name. */
  isDefaultPage: boolean;
  /** A page that was just made: put the caret in its title. */
  autoFocusTitle?: boolean;
  onRenamePage: (title: string) => void;
  /** Opens another page of this journal. */
  onOpenPage: (noteId: string) => void;
  selectedEntry: JournalEntrySummary | null;
  selectedEntryMessages: SnapshotMessage[];
  selectedEntryLoading: boolean;
  pinnedEntryCount: number;
  deckCount: number;
  crossEntrySources: JournalSourceSummary[];
  crossEntryLoading: boolean;
  scannedConversationCount: number;
  onJumpToEntry: (entryId: string) => void;
  onSynthesize: (scope: SynthesisScope) => Promise<boolean>;
  weekCandidates?: WeekCandidateCounts;
  onNotify: (tone: 'info' | 'success' | 'error', message: string) => void;
  /** Monotonic signal incremented on explicit conversation picks to open the Context Inspector. */
  openContextRequest?: number;
}

const CONTEXT_RAIL_KEY = 'journal.contextRail.open';

function readRailOpen(): boolean {
  // Default collapsed so the writing canvas opens with generous editorial
  // measure; users can toggle the Context Inspector any time via ⌘. or the
  // top-bar control.
  if (window.matchMedia('(max-width: 1023px)').matches) return false;
  try {
    return localStorage.getItem(CONTEXT_RAIL_KEY) === '1';
  } catch {
    return false;
  }
}

function countWords(markdown: string): number {
  if (!markdown) return 0;
  const stripped = markdown
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`[^`]*`/g, ' ')
    .replace(/!?\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/[#>*_~`-]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!stripped) return 0;
  return stripped.split(' ').filter(Boolean).length;
}

/**
 * The page and what sits beside it: a writing column on the desk, and a
 * context rail holding the picked conversation, the kept highlights and
 * Synthesize. The rail can be put away (⌘.) when the page wants the room.
 * Spec §5, §6.
 */
export function EntryEditor({
  activeNote,
  isLoadingNote,
  loadError,
  saveError,
  hasPendingChanges,
  isSaving,
  onSaveNow,
  onUpdateNoteContent,
  onAddHighlight,
  onRemoveHighlight,
  pinnedHighlightIds,
  onTogglePinnedHighlight,
  journalName,
  pageTitle,
  isDefaultPage,
  autoFocusTitle = false,
  onRenamePage,
  onOpenPage,
  selectedEntry,
  selectedEntryMessages,
  selectedEntryLoading,
  pinnedEntryCount,
  deckCount,
  crossEntrySources,
  crossEntryLoading,
  scannedConversationCount,
  onJumpToEntry,
  onSynthesize,
  weekCandidates,
  onNotify,
  openContextRequest = 0,
}: EntryEditorProps) {
  const api = useApi();
  const navigate = useAppNavigate();
  const editorContainerRef = useRef<HTMLDivElement | null>(null);
  const [tiptapEditor, setTiptapEditor] = useState<Editor | null>(null);
  const isCompactLayout = useMediaQuery('(max-width: 1023px)');
  const [railOpen, setRailOpen] = useState(readRailOpen);
  const [hover, setHover] = useState<CitationHover | null>(null);
  const [seenOpenRequest, setSeenOpenRequest] = useState(openContextRequest);
  if (seenOpenRequest !== openContextRequest) {
    setSeenOpenRequest(openContextRequest);
    if (openContextRequest > 0) setRailOpen(true);
  }
  useEffect(() => {
    if (openContextRequest <= 0) return;
    try {
      localStorage.setItem(CONTEXT_RAIL_KEY, '1');
    } catch {
      // Preference only.
    }
  }, [openContextRequest]);
  const readerSession = useReaderStore((state) => state.session);
  const openReader = useReaderStore((state) => state.open);
  const setReaderIndex = useReaderStore((state) => state.setIndex);
  const closeReader = useReaderStore((state) => state.close);
  const noteSources = useMemo(
    () => (activeNote?.sources ?? []).map((source, index) => toJournalCitationSource(source, activeNote?.citations?.[index])),
    [activeNote?.citations, activeNote?.sources],
  );
  const citationMap = useMemo(() => journalCitationMap(noteSources), [noteSources]);

  useEffect(() => {
    setHover(null);
  }, [activeNote?.id]);

  useEffect(() => {
    if (readerSession?.ownerKey.startsWith('journal:') && readerSession.ownerKey !== `journal:${activeNote?.id ?? ''}`) {
      closeReader();
    }
  }, [activeNote?.id, closeReader, readerSession?.ownerKey]);

  useEffect(() => () => {
    if (useReaderStore.getState().session?.ownerKey.startsWith('journal:')) closeReader();
  }, [closeReader]);

  const openJournalCitation = useCallback((number: number, occurrence: number | null = null) => {
    setHover(null);
    const source = citationMap.get(number);
    if (!source || !activeNote) return;
    const citations = [...citationMap.entries()].sort(([a], [b]) => a - b).map(([, value]) => value);
    const index = citations.findIndex((candidate) => candidate.citationId === number);
    openReader(`journal:${activeNote.id}`, citations, index, source.anchoredBy?.length ? null : occurrence);
  }, [activeNote, citationMap, openReader]);
  const handleCitationHover = useCallback((number: number, occurrence: number, rect: DOMRect) => {
    const source = citationMap.get(number);
    setHover({ number, occurrence: source?.anchoredBy?.length ? null : occurrence, rect });
  }, [citationMap]);
  const handleCitationLeave = useCallback(() => {
    setHover(null);
  }, []);
  // The page on screen, so a slow lookup does not act on one the reader left.
  const shownNoteId = useRef<string | null>(null);
  useEffect(() => {
    shownNoteId.current = activeNote?.id ?? null;
    return () => {
      shownNoteId.current = null;
    };
  }, [activeNote?.id]);
  // The link clicked last: a slower lookup for one clicked before it gives way.
  const latestWikilink = useRef(0);
  const handleWikilinkClick = useCallback((rawTitle: string) => {
    const target = rawTitle.split('|')[0]?.split('#')[0]?.trim() ?? '';
    if (!target || !activeNote) return;
    const needle = target.toLowerCase();
    const click = ++latestWikilink.current;
    const left = () => shownNoteId.current !== activeNote.id || latestWikilink.current !== click;

    void (async () => {
      const notesResult = await api.listWorkspaceNotes();
      if (left()) return;
      if (notesResult.ok) {
        const named = notesResult.data.notes.filter((note) => note.title.trim().toLowerCase() === needle);
        // Journals can hold pages of the same name: this one's own comes first.
        const matchedNote = named.find((note) => note.journalId === activeNote.journalId) ?? named[0];
        if (matchedNote) {
          if (matchedNote.journalId === activeNote.journalId) {
            onOpenPage(matchedNote.id);
            return;
          }
          const params = new URLSearchParams({ noteId: matchedNote.id });
          if (matchedNote.journalId) {
            params.set('journalSpaceId', matchedNote.journalId);
          }
          navigate(`/journals?${params.toString()}`);
          return;
        }
      }

      const docsResult = await api.listAllDocuments();
      if (left()) return;
      if (docsResult.ok) {
        const matchedDoc = docsResult.data.find((doc) => {
          const name = doc.fileName.trim().toLowerCase();
          const stem = name.replace(/\.[^.]+$/, '');
          return name === needle || stem === needle;
        });
        if (matchedDoc) {
          const { source } = fromDocumentMetadata(matchedDoc);
          openReader(`journal:${activeNote.id}`, [source], 0, null, { citing: false });
          return;
        }
      }

      onNotify('info', `No note or document named “${target}” was found.`);
    })();
  }, [activeNote, api, navigate, onNotify, onOpenPage, openReader]);
  const openJournalSource = useCallback((clickedSource: SourceWithMetadata, _occurrence?: number | null, chunkId?: string) => {
    if (!activeNote) return;
    const source = noteSources.find((candidate) => candidate.citationId === clickedSource.citationId) ?? clickedSource;
    if (!chunkId || chunkId === source.chunkId) {
      openJournalCitation(source.citationId ?? 0);
      return;
    }
    const excerpt = source.chunkExcerpts?.find((chunk) => chunk.chunkId === chunkId);
    if (!excerpt) {
      openJournalCitation(source.citationId ?? 0);
      return;
    }
    const citations = [...citationMap.entries()].sort(([a], [b]) => a - b).map(([, value]) => value);
    const index = citations.findIndex((candidate) => candidate.citationId === source.citationId);
    // The shared reader resolves the selected passage from source metadata.
    const selected = {
      ...source,
      chunkId: excerpt.chunkId,
      content: excerpt.excerpt,
      excerpt: excerpt.excerpt,
      section: excerpt.section ?? source.section,
      pageNumber: excerpt.pageNumber ?? source.pageNumber,
      ...(source.anchoredBy?.length
        ? {
            anchoredBy: [
              {
                occurrence: 0,
                relation: source.anchoredBy[0]!.relation,
                anchors: excerpt.excerpt ? [{ exact: excerpt.excerpt, span: null }] : source.anchoredBy[0]!.anchors,
              },
            ],
          }
        : {}),
    };
    if (index < 0) return;
    citations[index] = selected;
    openReader(`journal:${activeNote.id}`, citations, index, null);
  }, [activeNote, citationMap, noteSources, openJournalCitation, openReader]);

  useEffect(() => {
    if (isCompactLayout) setRailOpen(false);
  }, [isCompactLayout]);

  const toggleRail = useCallback(() => {
    setRailOpen((open) => {
      try {
        localStorage.setItem(CONTEXT_RAIL_KEY, open ? '0' : '1');
      } catch {
        // Preference only.
      }
      return !open;
    });
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && event.key === '.') {
        event.preventDefault();
        toggleRail();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [toggleRail]);

  const date = useMemo(() => {
    if (activeNote?.updatedAt) {
      const d = new Date(activeNote.updatedAt);
      if (!Number.isNaN(d.getTime())) return d;
    }
    return new Date();
  }, [activeNote?.updatedAt]);

  const wordCount = useMemo(() => countWords(activeNote?.content ?? ''), [activeNote?.content]);

  // The Journal's one capture verb rides in the editor's selection toolbar so a
  // selection never grows a second floating bar.
  const selectionActions = useMemo<SelectionAction[]>(
    () => [
      {
        id: 'journal.highlight',
        label: 'Save highlight',
        onSelect: (text) => onAddHighlight(text),
      },
    ],
    [onAddHighlight],
  );

  const ready = !loadError && !isLoadingNote && Boolean(activeNote);
  const contextItemCount = (activeNote?.highlights.length ?? 0) + noteSources.length + (selectedEntry ? 1 : 0);

  return (
    <main className="relative flex min-h-0 min-w-0 flex-1 bg-bg">
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
        <div className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto [scrollbar-gutter:stable]">
          <div className="journal-editorial-sheet flex w-full flex-1 flex-col pb-16">
            {loadError ? (
              <p className="mx-auto w-full max-w-[740px] px-8 pt-8 text-sm text-danger-fg lg:px-14">{loadError}</p>
            ) : isLoadingNote || !activeNote ? (
              <p className="mx-auto w-full max-w-[740px] px-8 pt-8 text-sm text-text-muted lg:px-14">Loading journal…</p>
            ) : (
              <>
                <EntryHeader
                  date={date}
                  journalName={journalName}
                  pageId={activeNote.id}
                  pageTitle={isDefaultPage ? null : pageTitle}
                  autoFocusTitle={autoFocusTitle}
                  onRename={onRenamePage}
                  wordCount={wordCount}
                  lastEditedAt={activeNote.updatedAt}
                  hasPendingChanges={hasPendingChanges}
                  isSaving={isSaving}
                  saveError={saveError}
                  onRetrySave={onSaveNow}
                  toolbar={<JournalFormattingPill editor={tiptapEditor} />}
                  actions={
                    <Tooltip>
                      <TooltipTrigger asChild>
                        <button
                          type="button"
                          onClick={toggleRail}
                          aria-label={railOpen ? 'Hide context inspector' : 'Show conversation and highlights'}
                          aria-expanded={railOpen}
                          className={cn(
                            'pressable inline-flex h-7 items-center gap-1.5 rounded-lg border px-2 text-xs font-medium transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                            railOpen
                              ? 'border-accent/30 bg-accent-muted text-accent shadow-sm'
                              : 'border-border-subtle bg-surface text-text-secondary shadow-sm hover:border-border-default hover:text-text-primary',
                          )}
                        >
                          {railOpen ? (
                            <PanelRightClose className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
                          ) : (
                            <PanelRight className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
                          )}
                          <span className="hidden sm:inline">Context</span>
                          {contextItemCount > 0 ? (
                            <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-[hsl(var(--text-primary)/0.08)] px-1 text-xxs font-medium tabular-nums text-text-secondary">
                              {contextItemCount}
                            </span>
                          ) : null}
                        </button>
                      </TooltipTrigger>
                      <TooltipContent>
                        <span className="inline-flex items-center gap-2">
                          <span>{railOpen ? 'Hide context inspector' : 'Show conversation and highlights'}</span>
                          <kbd className="font-mono text-xxs opacity-70">⌘.</kbd>
                        </span>
                      </TooltipContent>
                    </Tooltip>
                  }
                />
                <div
                  ref={editorContainerRef}
                  className="journal-editorial-prose mx-auto min-h-[52vh] w-full max-w-[740px] flex-1 px-8 font-serif text-lg font-normal leading-[1.85] text-text-primary lg:px-14"
                >
                  <TiptapEditor
                    value={activeNote.content ?? ''}
                    onChange={onUpdateNoteContent}
                    onEditorReady={setTiptapEditor}
                    ariaLabel="Journal entry"
                    placeholder="A thought, a question, a place to begin…"
                    selectionActions={selectionActions}
                    citationNumbers={[...citationMap.keys()]}
                    onCitationClick={openJournalCitation}
                    onCitationHover={handleCitationHover}
                    onCitationLeave={handleCitationLeave}
                    onWikilinkClick={handleWikilinkClick}
                  />
                </div>
                <CitationHoverCard hover={hover} source={hover ? citationMap.get(hover.number) ?? null : null} />
              </>
            )}
          </div>
        </div>

        {ready && activeNote ? (
          <div className="shrink-0 border-t border-border-subtle bg-bg">
            <div className="mx-auto w-full max-w-[740px] min-w-0 px-8 py-2.5 lg:px-14">
              <EntryActionRail
                selectedEntryId={selectedEntry?.id ?? null}
                pinnedCount={pinnedEntryCount}
                deckCount={deckCount}
                onSynthesize={onSynthesize}
                disabled={!activeNote}
                weekCandidates={weekCandidates}
              />
            </div>
          </div>
        ) : null}
      </div>

      {ready && activeNote && railOpen ? (
        <JournalContextRail
          selectedEntryId={selectedEntry?.id ?? null}
          highlightCount={activeNote.highlights.length}
          sourceCount={noteSources.length}
          onClose={toggleRail}
          conversation={
            <EntryFromConversation
              embedded
              entry={selectedEntry}
              messages={selectedEntryMessages}
              isLoading={selectedEntryLoading}
              crossEntrySources={crossEntrySources}
              crossEntryLoading={crossEntryLoading}
              scannedConversationCount={scannedConversationCount}
              onJumpToEntry={onJumpToEntry}
              onNotify={onNotify}
            />
          }
          highlights={
            <EntryHighlightsStrip
              embedded
              highlights={activeNote.highlights}
              pinnedIds={pinnedHighlightIds}
              onAddHighlight={onAddHighlight}
              onRemoveHighlight={onRemoveHighlight}
              onTogglePinned={onTogglePinnedHighlight}
              editorContainerRef={editorContainerRef}
              showFloatingToolbar={false}
            />
          }
          sources={
            noteSources.length === 0 ? (
              <div className="px-1 py-10 text-center">
                <p className="text-ui font-medium text-text-secondary">No sources saved yet</p>
                <p className="mx-auto mt-1 max-w-[230px] text-xs leading-relaxed text-text-muted">
                  Sources attached to journal syntheses will appear here.
                </p>
              </div>
            ) : (
              <section aria-label="Saved sources">
                <h3 className="mb-2 font-sans text-sm font-semibold text-text-primary">Sources & citations</h3>
                <p className="mb-4 text-xs leading-relaxed text-text-muted">
                  Select a source here or a citation in the page text to open its passage.
                </p>
                <SourceCitations
                  sources={noteSources}
                  onViewSource={openJournalSource}
                />
              </section>
            )
          }
        />
      ) : null}
      {readerSession?.ownerKey === `journal:${activeNote?.id ?? ''}` ? (
        <FilePreviewModal
          isOpen
          presentation="reading-pane"
          onClose={closeReader}
          source={readerSession.citations[readerSession.index] ?? null}
          initialLocator={readerSession.citations[readerSession.index]
            ? locatorFromSource(readerSession.citations[readerSession.index]!, readerSession.citations[readerSession.index]!.chunkId)
            : null}
          citations={readerSession.citations}
          citationIndex={readerSession.index}
          onCitationIndexChange={setReaderIndex}
          ownerKey={readerSession.ownerKey}
          occurrence={readerSession.occurrence}
          citationContent={activeNote?.content ?? ''}
        />
      ) : null}
    </main>
  );
}
