/**
 * The source reader that sits beside a text.
 *
 * One reader for the surface it sits beside (a chat thread or a lesson), not
 * one per message or section: the reader is a third pane, and a pane that
 * existed once per answer could only ever be an overlay on top of the answer
 * it belonged to.
 *
 * `ownerKey` is the text the open citations came from. It is what lets an
 * answer light the citation the reader is showing without lighting the same
 * number in every other answer on screen.
 */

import { create } from 'zustand';

import type { SourceWithMetadata } from '@/types/conversation';

/** Narrower than this and the reader is a column of broken lines. */
export const READER_MIN_WIDTH = 380;
/** Wider than this and the document is a strip of text in an empty field. */
export const READER_MAX_WIDTH = 900;
export const READER_DEFAULT_WIDTH = 560;
/**
 * The chat column the reader must leave standing.
 *
 * The same number decides both whether the reader may dock at all and how far
 * it may be dragged, so the answer never becomes the narrower of the two.
 */
export const READER_MIN_CHAT_WIDTH = 560;

const WIDTH_KEY = 'chat.reader.width';

export interface ReaderSession {
  /** The message these citations belong to. */
  ownerKey: string;
  citations: SourceWithMetadata[];
  index: number;
  /**
   * Which `[n]` mark in the answer was clicked, counted per source in reading
   * order. An answer cites one source from several sentences, and each means a
   * different passage of it. Null when the reader was opened on the source as a
   * whole — from the source list, or by stepping to it.
   */
  occurrence: number | null;
  /**
   * Whether the reader is showing what a text cites. Reading mode hides
   * citations, and with them a reader opened from one; a source opened to be
   * read for itself (a saved source, a practice attempt's material) stays.
   */
  citing: boolean;
  /** Specific excerpt chunk within a multi-excerpt source to locate first. */
  excerptChunkId?: string | null;
  /** Originating conversation ID (tangent-aware) when opened from a chat thread. */
  conversationId?: string | null;
}

export interface ReaderOpenOptions {
  /** False for a source opened to be read for itself, not from a citation. Default true. */
  citing?: boolean;
  /** Specific excerpt chunk within a multi-excerpt source to locate. */
  excerptChunkId?: string | null;
  /** Originating conversation ID when opened from a chat or tangent. */
  conversationId?: string | null;
}

export interface ReaderState {
  session: ReaderSession | null;
  width: number;
  /** Number of mounted `<ReaderPane />` hosts currently able to display `session`. */
  mountedPanes: number;
  /**
   * Where a citation turned out to be, once a viewer resolved it (a PDF page,
   * a heading). Keyed by chunk id, so every answer citing that chunk says the
   * page, not just the one whose reader resolved it.
   */
  resolvedLocations: Map<string, string>;
  open: (
    _ownerKey: string,
    _citations: SourceWithMetadata[],
    _index: number,
    _occurrence?: number | null,
    _options?: ReaderOpenOptions
  ) => void;
  setIndex: (_index: number) => void;
  close: () => void;
  release: (_ownerKey: string) => void;
  setWidth: (_px: number) => void;
  rememberResolvedLocation: (_chunkId: string, _label: string) => void;
  registerPane: () => () => void;
}

const clampWidth = (px: number): number =>
  Math.round(Math.min(READER_MAX_WIDTH, Math.max(READER_MIN_WIDTH, px)));

function readStoredWidth(): number {
  try {
    const stored = Number(localStorage.getItem(WIDTH_KEY));
    return Number.isFinite(stored) && stored > 0 ? clampWidth(stored) : READER_DEFAULT_WIDTH;
  } catch {
    return READER_DEFAULT_WIDTH;
  }
}

function writeStoredWidth(px: number): void {
  try {
    localStorage.setItem(WIDTH_KEY, String(px));
  } catch {
    // Preference only.
  }
}

export const useReaderStore = create<ReaderState>((set, get) => ({
  session: null,
  width: readStoredWidth(),
  mountedPanes: 0,
  resolvedLocations: new Map(),

  open: (ownerKey, citations, index, occurrence = null, options = {}) => {
    if (citations.length === 0) return;
    const resolvedIndex = Math.min(citations.length - 1, Math.max(0, index));
    const target = citations[resolvedIndex];
    set({
      session: {
        ownerKey,
        citations,
        index: resolvedIndex,
        occurrence,
        citing: options.citing ?? true,
        excerptChunkId: options.excerptChunkId ?? null,
        conversationId:
          options.conversationId !== undefined
            ? options.conversationId
            : (target?.conversationId ?? null),
      },
    });
  },

  setIndex: (index) =>
    set((state) => {
      const session = state.session;
      if (!session) return {};
      const next = Math.min(session.citations.length - 1, Math.max(0, index));
      if (next === session.index) return {};
      // Stepping to another source leaves the clicked mark and excerpt behind.
      return {
        session: {
          ...session,
          index: next,
          occurrence: null,
          excerptChunkId: null,
        },
      };
    }),

  close: () => {
    if (!get().session) return;
    set({ session: null });
  },

  release: (ownerKey) => {
    if (get().session?.ownerKey !== ownerKey) return;
    set({ session: null });
  },

  setWidth: (px) => {
    const width = clampWidth(px);
    if (width === get().width) return;
    writeStoredWidth(width);
    set({ width });
  },

  rememberResolvedLocation: (chunkId, label) => {
    if (!chunkId || !label) return;
    set((state) => {
      if (state.resolvedLocations.get(chunkId) === label) return {};
      const resolvedLocations = new Map(state.resolvedLocations);
      resolvedLocations.set(chunkId, label);
      return { resolvedLocations };
    });
  },

  registerPane: () => {
    set((state) => ({ mountedPanes: state.mountedPanes + 1 }));
    return () => {
      set((state) => ({ mountedPanes: Math.max(0, state.mountedPanes - 1) }));
    };
  },
}));
