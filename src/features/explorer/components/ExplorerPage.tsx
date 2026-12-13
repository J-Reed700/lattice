import { useEffect, useEffectEvent, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { open } from '@tauri-apps/plugin-dialog';
import { useSearchParams } from 'react-router';

import { SplitHandle } from '@/components/ui/SplitHandle';
import { useApi } from '@/contexts/ApiContext';
import {
  DEFAULT_CHAT_EXPAND_STAGE,
  cycleChatExpandStage,
  halfChatWidthPx,
  isChatExpanded,
  isChatWidescreen,
  type ChatExpandStage,
} from '@/features/chat';
import { useCodeTangentSurface } from '@/features/code-tangents';
import {
  explorerFoldersQueryOptions,
  resolveExplorerRoot,
  useExplorerFolderMutations,
  useExplorerIndexCommands,
  useExplorerIndexStatus,
  useExplorerIndexStatusEvents,
} from '@/features/explorer/api/queries';
import { flushPendingEdit, useExplorerStore } from '@/features/explorer/stores/explorerStore';
import { confirmLeaving, dirtyPaths, registerEditorFlush } from '@/features/file-edit';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import { READER_FOCUSED_CHAT_WIDTH, ReaderPane } from '@/features/reading/components/ReaderPane';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import {
  READER_MAX_WIDTH,
  READER_MIN_CHAT_WIDTH,
  READER_MIN_WIDTH,
  useReaderStore,
} from '@/features/reading/stores/readerStore';
import { cn } from '@/lib/utils';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';

import { ExplorerChat } from './ExplorerChat';
import { ExplorerFileView } from './ExplorerFileView';
import { ExplorerLeaveGuard } from './ExplorerLeaveGuard';
import { ExplorerSearch } from './ExplorerSearch';
import { ExplorerStart } from './ExplorerStart';
import { ExplorerTree } from './ExplorerTree';
import { FolderSettingsDialog, type FolderSettingsTarget } from './FolderSettingsDialog';
import { ScopeBar } from './ScopeBar';
import { useExplorerThread } from '../hooks/useExplorerThread';

import './explorer.css';

const TREE_WIDTH_KEY = 'explorer.treeWidth';
const TREE_HIDDEN_KEY = 'explorer.treeHidden';
const CHAT_WIDTH_KEY = 'explorer.chatWidth';
const TREE_DEFAULT = 240;
const CHAT_DEFAULT = 440;
const TREE_MIN = 160;
const CHAT_MIN = 340;
/** The file view keeps at least this much between the tree and the chat. */
const VIEWER_MIN = 320;

function readWidth(key: string, fallback: number): number {
  try {
    const value = Number(localStorage.getItem(key));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  } catch {
    return fallback;
  }
}

function writeWidth(key: string, value: number): void {
  try {
    localStorage.setItem(key, String(Math.round(value)));
  } catch {
    // Preference only.
  }
}

function readFlag(key: string): boolean {
  try {
    return localStorage.getItem(key) === '1';
  } catch {
    return false;
  }
}

function writeFlag(key: string, value: boolean): void {
  try {
    localStorage.setItem(key, value ? '1' : '0');
  } catch {
    // Preference only.
  }
}

/**
 * Explorer: a folder from disk beside a chat.
 *
 * Tree | file | chat. The chat is the ordinary one, on a thread bound to the
 * folder; it can read the folder, and its line references light up the file.
 */
export function ExplorerPage() {
  const api = useApi();
  const root = useExplorerStore((state) => state.root);
  const switchRoot = useExplorerStore((state) => state.switchRoot);
  const queryClient = useQueryClient();
  const index = useExplorerIndexCommands();
  const { setSettings } = useExplorerFolderMutations();
  const loadSpaces = useConversationsStore((state) => state.loadSpaces);
  const { fetchDownloadedModels } = useDownloadedModels();
  /** The folder being resolved before it opens. */
  const [opening, setOpening] = useState<string | null>(null);
  const [closing, setClosing] = useState(false);
  const [searching, setSearching] = useState(false);
  const [settingsFor, setSettingsFor] = useState<FolderSettingsTarget | null>(null);
  const [treeWidth, setTreeWidth] = useState(() => readWidth(TREE_WIDTH_KEY, TREE_DEFAULT));
  const [chatWidth, setChatWidth] = useState(() => readWidth(CHAT_WIDTH_KEY, CHAT_DEFAULT));
  const [treeHidden, setTreeHidden] = useState(() => readFlag(TREE_HIDDEN_KEY));
  const [chatExpandStage, setChatExpandStage] = useState<ChatExpandStage>(DEFAULT_CHAT_EXPAND_STAGE);
  const chatHalf = chatExpandStage === 'half';
  const chatWide = isChatWidescreen(chatExpandStage);
  const [rowWidth, setRowWidth] = useState(0);
  const openPath = useExplorerStore((state) => state.openPath);
  const highlightNonce = useExplorerStore((state) => state.highlight?.nonce ?? 0);
  const rowRef = useRef<HTMLDivElement>(null);
  const chatRef = useRef<HTMLElement>(null);
  const threads = useExplorerThread(root?.root ?? null, root?.name ?? '');
  // A tangent on this folder's code hangs from the thread the chat beside it shows.
  const activeThreadId = threads.activeId;
  useCodeTangentSurface(root ? { root: root.root, reviewId: null, threadId: () => activeThreadId } : null);
  const askInChat = () => chatRef.current?.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message composer"]')?.focus();

  // The chat column needs what Chat loads on mount: spaces and models.
  const loadChatColumnData = useEffectEvent(() => {
    void loadSpaces();
    void fetchDownloadedModels();
  });

  useEffect(() => {
    loadChatColumnData();
  }, []);

  // Whenever a folder is open (the persisted one on launch included), its
  // index is opened too: started, resumed, or simply reported.
  const rootPath = root?.root ?? null;
  useEffect(() => {
    if (!rootPath) return;
    let current = true;
    void index.open(rootPath, () => current);
    return () => {
      current = false;
    };
  }, [index, rootPath]);

  // Progress arrives as events, for the scope bar, the chat and the folders list.
  useExplorerIndexStatusEvents();
  const indexStatus = useExplorerIndexStatus(rootPath);

  // The window closing asks about unsaved work for the whole app, and first takes what the open editor has not handed over.
  useEffect(() => registerEditorFlush(flushPendingEdit), []);

  useEffect(() => writeWidth(TREE_WIDTH_KEY, treeWidth), [treeWidth]);
  useEffect(() => writeWidth(CHAT_WIDTH_KEY, chatWidth), [chatWidth]);
  useEffect(() => writeFlag(TREE_HIDDEN_KEY, treeHidden), [treeHidden]);
  useEffect(() => setChatExpandStage(DEFAULT_CHAT_EXPAND_STAGE), [rootPath]);

  // Clicking a file or line reference in wide-screen chat restores the split view so the file is visible.
  const prevReveal = useRef({ openPath, highlightNonce });
  useEffect(() => {
    const prev = prevReveal.current;
    if (prev.openPath !== openPath || prev.highlightNonce !== highlightNonce) {
      prevReveal.current = { openPath, highlightNonce };
      setChatExpandStage((stage) => (stage === 'wide' ? 'compact' : stage));
    }
  }, [openPath, highlightNonce]);

  // ⌘\ hides and shows the folder tree, as it does Chat's sidebar.
  useEffect(() => {
    if (!rootPath || chatWide) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && event.key === '\\') {
        event.preventDefault();
        setTreeHidden((hidden) => !hidden);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [rootPath, chatWide]);

  useEffect(() => {
    const element = rowRef.current;
    if (!element || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => setRowWidth(element.clientWidth));
    observer.observe(element);
    setRowWidth(element.clientWidth);
    return () => observer.disconnect();
  }, [root]);

  /** Opens `path` and says whether it opened; a folder from the list keeps the name it was given there. */
  const tryOpenRoot = async (path: string, name?: string): Promise<boolean> => {
    setOpening(path);
    try {
      const result = await resolveExplorerRoot(path, api);
      if (!result.ok) {
        toast.error("Couldn't open that folder", { message: result.error });
        return false;
      }
      // The folder is open once the person has said what becomes of unsaved edits in the one it replaces.
      return await switchRoot({ ...result.data, name: name ?? result.data.name });
    } finally {
      setOpening(null);
    }
  };
  const openRoot = async (path: string, name?: string) => {
    await tryOpenRoot(path, name);
  };

  // Another page links here with `?root=`, maybe `?path=` and `?line=`
  // (Reviewer's switch, Review's "Open in Explorer"): the folder opens, or
  // stays open as it is, with that file showing, at that line when there is
  // one. The link leaves the address once read, so Back or a reload does not
  // follow it again.
  const [searchParams, setSearchParams] = useSearchParams();
  const linkedRoot = searchParams.get('root');
  const linkedPath = searchParams.get('path');
  const linkedLine = searchParams.get('line');
  const followedLink = useRef<string | null>(null);
  const followLink = useEffectEvent(async (target: string, path: string | null, line: number | null) => {
    setSearchParams(
      (params) => {
        params.delete('root');
        params.delete('path');
        params.delete('line');
        return params;
      },
      { replace: true }
    );
    const opened = useExplorerStore.getState().root?.root === target || (await tryOpenRoot(target));
    if (!opened || !path) return;
    // Lights up the line and scrolls to it, as a line reference in an answer does.
    if (line) useExplorerStore.getState().reveal(path, { startLine: line, endLine: line });
    else useExplorerStore.getState().showFile(path);
  });
  useEffect(() => {
    if (!linkedRoot) {
      followedLink.current = null;
      return;
    }
    const link = `${linkedRoot}\n${linkedPath ?? ''}\n${linkedLine ?? ''}`;
    if (followedLink.current === link) return;
    followedLink.current = link;
    const line = Number(linkedLine);
    void followLink(linkedRoot, linkedPath, Number.isInteger(line) && line >= 1 ? line : null);
  }, [linkedRoot, linkedPath, linkedLine]);

  // Closing waits for the batch in flight and a save, so it says so.
  const closeFolder = async () => {
    setClosing(true);
    try {
      // Unsaved edits are asked about before anything is closed, not after.
      flushPendingEdit();
      const unsaved = rootPath ? dirtyPaths(rootPath) : [];
      if (rootPath && unsaved.length > 0 && !(await confirmLeaving(rootPath, unsaved))) return;
      await index.close(rootPath);
      await switchRoot(null);
    } finally {
      setClosing(false);
    }
  };

  const rebuildIndex = async (retry: boolean) => {
    if (!rootPath) return;
    // Opening a failed index again retries it without wiping what it has.
    await index.rebuild(rootPath, retry);
  };

  /** The open folder's row, read fresh: its settings may have changed on the start screen. */
  const openSettings = async () => {
    if (!rootPath) return;
    let folder: FolderSettingsTarget | undefined;
    try {
      const list = await queryClient.fetchQuery({ ...explorerFoldersQueryOptions(api), staleTime: 0 });
      folder = list.folders.find((item) => item.root === rootPath);
      if (!folder) throw new Error('It isn’t in Your folders yet. Try again in a moment.');
    } catch (error) {
      toast.error("Couldn't load this folder's settings", {
        message: error instanceof Error ? error.message : String(error),
      });
      return;
    }
    setSettingsFor(folder);
  };

  const saveSettings = async (target: FolderSettingsTarget, instructions: string, spaceId: string) => {
    try {
      await setSettings.mutateAsync({ root: target.root, instructions, spaceId });
      return true;
    } catch (error) {
      toast.error("Couldn't save this folder's settings", {
        message: error instanceof Error ? error.message : String(error),
      });
      return false;
    }
  };

  const chooseFolder = async (defaultPath?: string) => {
    const picked = await open({ directory: true, multiple: false, defaultPath });
    if (typeof picked === 'string') await openRoot(picked);
  };

  const [readerFocused, setReaderFocused] = useState(false);
  const readerSession = useReaderStore((state) => state.session);
  const readerWidth = useReaderStore((state) => state.width);
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const readerOpen = Boolean(
    readerSession?.citations[readerSession.index] &&
      (!readerSession.citing || showCitations)
  );

  // Each column yields before the file view does; the view keeps VIEWER_MIN.
  // A hidden tree takes no room, so the chat can have what it would have had.
  const room = Math.max(0, rowWidth - VIEWER_MIN);
  const treeFloor = treeHidden ? 0 : TREE_MIN;
  const chatMax = rowWidth ? Math.max(CHAT_MIN, room - treeFloor) : Math.max(CHAT_MIN, chatWidth);
  const desiredChatWidth = chatHalf
    ? halfChatWidthPx(rowWidth, CHAT_MIN, chatMax, CHAT_DEFAULT)
    : chatWidth;
  const baseChat = rowWidth ? Math.min(desiredChatWidth, chatMax) : desiredChatWidth;
  const tree = treeHidden ? 0 : rowWidth ? Math.min(treeWidth, Math.max(TREE_MIN, room - baseChat)) : treeWidth;
  const readerAvailableWidth = chatWide ? rowWidth : Math.max(0, rowWidth - tree - VIEWER_MIN);
  const readerCanDock = readerOpen && readerAvailableWidth >= READER_MIN_CHAT_WIDTH + READER_MIN_WIDTH;
  const dockedReaderWidth = readerCanDock
    ? Math.min(
        readerWidth,
        Math.max(
          READER_MIN_WIDTH,
          Math.min(READER_MAX_WIDTH, rowWidth * 0.6, readerAvailableWidth - READER_MIN_CHAT_WIDTH)
        )
      )
    : 0;
  const activeReaderWidth = readerCanDock && readerFocused
    ? Math.max(dockedReaderWidth, readerAvailableWidth - READER_FOCUSED_CHAT_WIDTH)
    : dockedReaderWidth;
  const dockedChatFloor = readerCanDock && readerFocused
    ? Math.min(CHAT_MIN, READER_FOCUSED_CHAT_WIDTH)
    : CHAT_MIN;
  // When the third-pane reader docks (and especially when expanded/focused),
  // yield chat width so tree + viewer (>= VIEWER_MIN) + chat + reader never
  // crush ExplorerFileView.
  const chat = rowWidth
    ? Math.min(baseChat, readerCanDock ? Math.max(dockedChatFloor, readerAvailableWidth - activeReaderWidth) : baseChat)
    : desiredChatWidth;
  const handleResizeChat = (width: number) => {
    setChatExpandStage(DEFAULT_CHAT_EXPAND_STAGE);
    setChatWidth(width);
  };
  const handleResetChat = () => {
    setChatExpandStage(DEFAULT_CHAT_EXPAND_STAGE);
    setChatWidth(CHAT_DEFAULT);
  };

  return (
    <div className="flex h-full min-h-0 w-full min-w-0 bg-bg">
      {root ? (
        // The scope bar heads the folder's two columns; the chat column has
        // its own thread bar at the same height beside it.
        <div ref={rowRef} className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
          <ExplorerLeaveGuard root={root.root} />
          {/* Hidden, not unmounted, when chat is widescreen so open files, tree and unsaved edits survive. */}
          <div className={chatWide ? 'hidden' : 'flex min-w-0 flex-1 flex-col'}>
            <ScopeBar
              root={root}
              onClose={() => void closeFolder()}
              closing={closing}
              indexStatus={indexStatus}
              onRebuildIndex={() => void rebuildIndex(false)}
              onRetryIndex={() => void rebuildIndex(true)}
              onSettings={() => void openSettings()}
              treeHidden={treeHidden}
              onToggleTree={() => setTreeHidden((hidden) => !hidden)}
            />
            <div className="flex min-h-0 flex-1">
              {/* Hidden, not unmounted, so the tree keeps its place and a search its results. */}
              <aside
                aria-label="Folder tree"
                className={treeHidden ? 'hidden' : 'flex h-full shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70'}
                style={{ width: tree }}
              >
                <ExplorerSearch key={root.root} root={root.root} onActiveChange={setSearching} />
                {/* Hidden, not unmounted, so what is open survives a search. */}
                <div className={searching ? 'hidden' : 'min-h-0 flex-1'}>
                  <ExplorerTree key={root.root} root={root.root} />
                </div>
              </aside>
              {!treeHidden && (
                <SplitHandle
                  label="Resize folder tree"
                  width={tree}
                  min={TREE_MIN}
                  max={Math.max(TREE_MIN, room - chat)}
                  side={1}
                  onResize={setTreeWidth}
                  onReset={() => setTreeWidth(TREE_DEFAULT)}
                />
              )}
              <main aria-label="File" className="h-full min-w-0 flex-1">
                <ExplorerFileView root={root.root} onAskInChat={askInChat} />
              </main>
            </div>
          </div>
          {!chatWide && (
            <SplitHandle
              label="Resize chat"
              width={chat}
              min={CHAT_MIN}
              max={Math.max(CHAT_MIN, room - tree)}
              side={-1}
              onResize={handleResizeChat}
              onReset={handleResetChat}
            />
          )}
          <section
            ref={chatRef}
            aria-label="Chat about this folder"
            data-expand-stage={chatExpandStage}
            data-expanded={isChatExpanded(chatExpandStage) ? 'true' : undefined}
            className={cn(
              'h-full min-w-0',
              chatWide ? 'flex-1' : 'shrink-0 border-l border-border-subtle',
            )}
            style={chatWide ? undefined : { width: chatHalf && rowWidth === 0 ? '50%' : chat }}
          >
            <ExplorerChat
              threads={threads}
              expandStage={chatExpandStage}
              onCycleExpand={() => setChatExpandStage(cycleChatExpandStage)}
            />
          </section>
          <ReaderPane
            rowWidth={rowWidth}
            availableWidth={readerAvailableWidth}
            resetKey={`${root.root}:${threads.activeId ?? ''}`}
            onFocusChange={setReaderFocused}
          />
          {settingsFor && (
            <FolderSettingsDialog
              folder={settingsFor}
              onCancel={() => setSettingsFor(null)}
              onSave={(instructions, spaceId) => saveSettings(settingsFor, instructions, spaceId)}
            />
          )}
        </div>
      ) : (
        <ExplorerStart
          opening={opening}
          onChoose={(defaultPath) => void chooseFolder(defaultPath)}
          onOpen={(folder) => void openRoot(folder.root, folder.name)}
        />
      )}
    </div>
  );
}
