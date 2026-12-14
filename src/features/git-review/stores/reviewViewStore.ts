/**
 * Review's UI state, and only that: how the toolbar, the diffs and the
 * columns are laid out, and what the reader has focused or selected. The
 * reviews, their files and diffs belong to the backend and live in React
 * Query (design §12.7).
 *
 * Preferences survive a restart under one key, `review.view`; the focused
 * column, the selection and which columns are collapsed belong to the session.
 */

import { create } from 'zustand';
import { persist } from 'zustand/middleware';

import { DEFAULT_DIFF_OPTIONS, type DiffOptions } from '../model/diffOptions';
import { CODE_PX_DEFAULT, clampCodePx, DEFAULT_ZOOM, stepCodePx, stepZoom, type ZoomLevel } from '../model/zoom';

export type DiffMode = 'unified' | 'split';
/** View mode rendered inside a review column (single-doc reading, editorial redline, or code diffs). */
export type ColumnViewMode = 'document' | 'redline' | 'unified' | 'split';
export type ToolbarState = 'full' | 'compact' | 'hidden';
export type ColumnOrder = 'tree' | 'largest' | 'discussions' | 'unviewed';
export type ColumnWidth = { kind: 'fit'; across: 1 | 2 | 3 } | { kind: 'px'; px: number };
export type ChatSide = 'left' | 'right';

/** Lines the reader picked in a column; sent with the next turn of the review's chat. */
export interface LineSelection {
  path: string;
  side: 'base' | 'head';
  startLine: number;
  lineCount: number;
}

export const MIN_COLUMN_PX = 420;
export const MAX_COLUMN_PX = 2400;
/** About 100 characters of 12.5 px mono. Split starts at twice this. */
export const DEFAULT_UNIFIED_PX = 760;
/** Per-column widths are kept for this many reviews, the ones touched last. */
export const MAX_REVIEWS_WITH_WIDTHS = 50;
/** The chat column's width: what Explorer's chat starts at, and what it may be dragged to. */
export const DEFAULT_CHAT_PX = 440;
export const MIN_CHAT_PX = 340;
export const MAX_CHAT_PX = 900;

export const REVIEW_VIEW_STORAGE_KEY = 'review.view';
const STORAGE_VERSION = 1;

export interface ReviewViewState {
  // Persisted.
  toolbar: ToolbarState;
  /** Full, then compact, then hidden, then full again. */
  cycleToolbar: () => void;
  diffMode: DiffMode;
  setDiffMode: (mode: DiffMode) => void;
  toggleDiffMode: (reviewId?: string, currentMode?: ColumnViewMode) => void;
  wrap: boolean;
  toggleWrap: () => void;
  diffOptions: DiffOptions;
  setDiffOptions: (options: DiffOptions) => void;
  defaultWidth: ColumnWidth;
  setDefaultWidth: (width: ColumnWidth) => void;
  columnOrder: ColumnOrder;
  setColumnOrder: (order: ColumnOrder) => void;
  fileRailOpen: boolean;
  toggleFileRail: () => void;
  /** The chat beside the columns: shown or collapsed to nothing, on which side, how wide. */
  chatOpen: boolean;
  setChatOpen: (open: boolean) => void;
  toggleChat: () => void;
  chatSide: ChatSide;
  swapChatSide: () => void;
  chatWidth: number;
  /** Clamped to the allowed range. */
  setChatWidth: (px: number) => void;
  autoCollapseViewed: boolean;
  setAutoCollapseViewed: (on: boolean) => void;
  /** How large the code is drawn, in pixels: half pixels between the bounds in `model/zoom.ts`. */
  codePx: number;
  setCodePx: (px: number) => void;
  /** A step larger (`1`) or smaller (`-1`); `0` is the usual size. */
  stepCode: (direction: 1 | -1 | 0) => void;
  /** Widths the reader dragged columns to, by review and path. */
  columnWidths: Record<string, Record<string, number>>;
  /** The reviews in `columnWidths`, least recently touched first: the 51st evicts the first. */
  columnWidthReviews: string[];
  /** `null` clears the column's own width. Widths are clamped to the allowed range. */
  setColumnWidth: (reviewId: string, path: string, px: number | null) => void;
  // Session only.
  /** How close the reader is: the map of every file, the strip, or one file in focus (design §12.12). */
  zoom: ZoomLevel;
  setZoom: (zoom: ZoomLevel) => void;
  /** One level nearer (`1`) or further (`-1`); the ends stay. */
  zoomBy: (direction: 1 | -1) => void;
  collapsed: Record<string, boolean>;
  toggleCollapsed: (path: string) => void;
  /**
   * Viewed columns the reader opened though viewed ones fold by themselves. Here, not in the strip, because the
   * map takes the strip away and brings it back: what the reader opened stays open.
   */
  reopened: Record<string, boolean>;
  setReopened: (path: string, open: boolean) => void;
  focusedPath: string | null;
  setFocusedPath: (path: string | null) => void;
  selection: LineSelection | null;
  setSelection: (selection: LineSelection | null) => void;
  /** Per-review session override for the active column view mode (e.g. document/redline/unified/split). */
  reviewModes: Record<string, ColumnViewMode>;
  setReviewMode: (reviewId: string, mode: ColumnViewMode) => void;
  /** The paths of the columns on screen, which the chat is told about with each turn. Published by the strip. */
  visiblePaths: string[];
  setVisiblePaths: (paths: readonly string[]) => void;
  /** Forgets what belongs to the review just left: collapsed and reopened columns, zoom, focus and selection. */
  resetSession: () => void;
}

type PersistedView = Pick<
  ReviewViewState,
  | 'toolbar'
  | 'diffMode'
  | 'wrap'
  | 'diffOptions'
  | 'defaultWidth'
  | 'columnOrder'
  | 'fileRailOpen'
  | 'chatOpen'
  | 'chatSide'
  | 'chatWidth'
  | 'autoCollapseViewed'
  | 'codePx'
  | 'columnWidths'
  | 'columnWidthReviews'
>;

const DEFAULTS: PersistedView = {
  toolbar: 'full',
  diffMode: 'unified',
  wrap: false,
  diffOptions: DEFAULT_DIFF_OPTIONS,
  defaultWidth: { kind: 'px', px: DEFAULT_UNIFIED_PX },
  columnOrder: 'tree',
  fileRailOpen: true,
  chatOpen: true,
  chatSide: 'right',
  chatWidth: DEFAULT_CHAT_PX,
  autoCollapseViewed: false,
  codePx: CODE_PX_DEFAULT,
  columnWidths: {},
  columnWidthReviews: [],
};

const NEXT_TOOLBAR: Record<ToolbarState, ToolbarState> = { full: 'compact', compact: 'hidden', hidden: 'full' };

export const clampColumnPx = (px: number): number => Math.round(Math.min(MAX_COLUMN_PX, Math.max(MIN_COLUMN_PX, px)));

export const clampChatPx = (px: number): number => Math.round(Math.min(MAX_CHAT_PX, Math.max(MIN_CHAT_PX, px)));

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const oneOf = <T extends string>(allowed: readonly T[], value: unknown, fallback: T): T =>
  allowed.find((candidate) => candidate === value) ?? fallback;

function sanitizeWidth(value: unknown): ColumnWidth {
  if (isRecord(value) && value.kind === 'fit' && (value.across === 1 || value.across === 2 || value.across === 3)) {
    return { kind: 'fit', across: value.across };
  }
  if (isRecord(value) && value.kind === 'px' && typeof value.px === 'number' && Number.isFinite(value.px)) {
    return { kind: 'px', px: clampColumnPx(value.px) };
  }
  return DEFAULTS.defaultWidth;
}

function sanitizeDiffOptions(value: unknown): DiffOptions {
  if (!isRecord(value)) return DEFAULTS.diffOptions;
  return {
    whitespace: oneOf(['exact', 'ignoreTrailing', 'ignoreAll'], value.whitespace, DEFAULTS.diffOptions.whitespace),
    eol: oneOf(['exact', 'normalize'], value.eol, DEFAULTS.diffOptions.eol),
  };
}

/** The kept widths, with anything that is not a review's path-to-pixels map left out, the oldest reviews dropped past the bound. */
function sanitizeWidths(widths: unknown, order: unknown): Pick<PersistedView, 'columnWidths' | 'columnWidthReviews'> {
  const kept: Record<string, Record<string, number>> = {};
  const reviews: string[] = [];
  const listed: unknown[] = Array.isArray(order) ? order : [];
  for (const reviewId of listed) {
    const own = isRecord(widths) && typeof reviewId === 'string' ? widths[reviewId] : undefined;
    if (typeof reviewId !== 'string' || !isRecord(own) || reviews.includes(reviewId)) continue;
    const byPath: Record<string, number> = {};
    for (const [path, px] of Object.entries(own)) {
      if (typeof px === 'number' && Number.isFinite(px)) byPath[path] = clampColumnPx(px);
    }
    if (Object.keys(byPath).length === 0) continue;
    kept[reviewId] = byPath;
    reviews.push(reviewId);
  }
  const recent = reviews.slice(-MAX_REVIEWS_WITH_WIDTHS);
  return {
    columnWidths: Object.fromEntries(recent.map((reviewId) => [reviewId, kept[reviewId]])),
    columnWidthReviews: recent,
  };
}

/**
 * Whatever storage holds, as a valid `PersistedView`: a field that is
 * missing, of another type or out of range takes its default, so an older
 * build's keys, a newer build's, or a hand edit never reach the UI.
 */
export function sanitizePersisted(value: unknown): PersistedView {
  const stored = isRecord(value) ? value : {};
  return {
    toolbar: oneOf(['full', 'compact', 'hidden'], stored.toolbar, DEFAULTS.toolbar),
    diffMode: oneOf(['unified', 'split'], stored.diffMode, DEFAULTS.diffMode),
    wrap: typeof stored.wrap === 'boolean' ? stored.wrap : DEFAULTS.wrap,
    diffOptions: sanitizeDiffOptions(stored.diffOptions),
    defaultWidth: sanitizeWidth(stored.defaultWidth),
    columnOrder: oneOf(['tree', 'largest', 'discussions', 'unviewed'], stored.columnOrder, DEFAULTS.columnOrder),
    fileRailOpen: typeof stored.fileRailOpen === 'boolean' ? stored.fileRailOpen : DEFAULTS.fileRailOpen,
    chatOpen: typeof stored.chatOpen === 'boolean' ? stored.chatOpen : DEFAULTS.chatOpen,
    chatSide: oneOf(['left', 'right'], stored.chatSide, DEFAULTS.chatSide),
    chatWidth:
      typeof stored.chatWidth === 'number' && Number.isFinite(stored.chatWidth)
        ? clampChatPx(stored.chatWidth)
        : DEFAULTS.chatWidth,
    autoCollapseViewed:
      typeof stored.autoCollapseViewed === 'boolean' ? stored.autoCollapseViewed : DEFAULTS.autoCollapseViewed,
    codePx:
      typeof stored.codePx === 'number' && Number.isFinite(stored.codePx) ? clampCodePx(stored.codePx) : DEFAULTS.codePx,
    ...sanitizeWidths(stored.columnWidths, stored.columnWidthReviews),
  };
}

export const useReviewViewStore = create<ReviewViewState>()(
  persist(
    (set) => ({
      ...DEFAULTS,
      zoom: DEFAULT_ZOOM,
      collapsed: {},
      reopened: {},
      focusedPath: null,
      selection: null,
      reviewModes: {},
      visiblePaths: [],

      cycleToolbar: () => set((state) => ({ toolbar: NEXT_TOOLBAR[state.toolbar] })),
      setDiffMode: (diffMode) => set({ diffMode }),
      toggleDiffMode: (reviewId, currentMode) =>
        set((state) => {
          const active = currentMode ?? (reviewId ? state.reviewModes[reviewId] : undefined) ?? state.diffMode;
          const next: DiffMode = active === 'split' ? 'unified' : 'split';
          return {
            diffMode: next,
            ...(reviewId ? { reviewModes: { ...state.reviewModes, [reviewId]: next } } : {}),
          };
        }),
      toggleWrap: () => set((state) => ({ wrap: !state.wrap })),
      setDiffOptions: (diffOptions) => set({ diffOptions }),
      setDefaultWidth: (width) => set({ defaultWidth: sanitizeWidth(width) }),
      setColumnOrder: (columnOrder) => set({ columnOrder }),
      toggleFileRail: () => set((state) => ({ fileRailOpen: !state.fileRailOpen })),
      setChatOpen: (chatOpen) => set({ chatOpen }),
      toggleChat: () => set((state) => ({ chatOpen: !state.chatOpen })),
      swapChatSide: () => set((state) => ({ chatSide: state.chatSide === 'right' ? 'left' : 'right' })),
      setChatWidth: (px) => {
        if (Number.isFinite(px)) set({ chatWidth: clampChatPx(px) });
      },
      setAutoCollapseViewed: (autoCollapseViewed) => set({ autoCollapseViewed }),
      setCodePx: (px) => {
        if (Number.isFinite(px)) set({ codePx: clampCodePx(px) });
      },
      stepCode: (direction) =>
        set((state) => ({ codePx: direction === 0 ? CODE_PX_DEFAULT : stepCodePx(state.codePx, direction) })),
      setZoom: (zoom) => set({ zoom }),
      zoomBy: (direction) => set((state) => ({ zoom: stepZoom(state.zoom, direction) })),

      setColumnWidth: (reviewId, path, px) =>
        set((state) => {
          const own = { ...state.columnWidths[reviewId] };
          if (px === null) {
            if (!(path in own)) return state;
            delete own[path];
          } else if (Number.isFinite(px)) {
            own[path] = clampColumnPx(px);
          } else {
            return state;
          }
          // This review is the most recently touched; the oldest past the bound go.
          const others = state.columnWidthReviews.filter((id) => id !== reviewId);
          const reviews = Object.keys(own).length === 0 ? others : [...others, reviewId].slice(-MAX_REVIEWS_WITH_WIDTHS);
          return {
            columnWidths: Object.fromEntries(
              reviews.map((id) => [id, id === reviewId ? own : state.columnWidths[id]]),
            ),
            columnWidthReviews: reviews,
          };
        }),

      toggleCollapsed: (path) =>
        set((state) => {
          const collapsed = { ...state.collapsed };
          if (collapsed[path]) delete collapsed[path];
          else collapsed[path] = true;
          return { collapsed };
        }),
      setReopened: (path, open) =>
        set((state) => {
          if ((state.reopened[path] === true) === open) return state;
          const reopened = { ...state.reopened };
          if (open) reopened[path] = true;
          else delete reopened[path];
          return { reopened };
        }),
      setFocusedPath: (focusedPath) => set({ focusedPath }),
      setSelection: (selection) => set({ selection }),
      setReviewMode: (reviewId, mode) =>
        set((state) => ({
          reviewModes: { ...state.reviewModes, [reviewId]: mode },
        })),
      setVisiblePaths: (paths) =>
        set((state) =>
          state.visiblePaths.length === paths.length && state.visiblePaths.every((path, at) => path === paths[at])
            ? state
            : { visiblePaths: [...paths] },
        ),
      resetSession: () =>
        set({ zoom: DEFAULT_ZOOM, collapsed: {}, reopened: {}, focusedPath: null, selection: null, visiblePaths: [] }),
    }),
    {
      name: REVIEW_VIEW_STORAGE_KEY,
      version: STORAGE_VERSION,
      partialize: (state): PersistedView => ({
        toolbar: state.toolbar,
        diffMode: state.diffMode,
        wrap: state.wrap,
        diffOptions: state.diffOptions,
        defaultWidth: state.defaultWidth,
        columnOrder: state.columnOrder,
        fileRailOpen: state.fileRailOpen,
        chatOpen: state.chatOpen,
        chatSide: state.chatSide,
        chatWidth: state.chatWidth,
        autoCollapseViewed: state.autoCollapseViewed,
        codePx: state.codePx,
        columnWidths: state.columnWidths,
        columnWidthReviews: state.columnWidthReviews,
      }),
      // A stored version this build doesn't know (older, or newer after a
      // downgrade) keeps what still reads as valid and defaults the rest.
      migrate: (stored) => sanitizePersisted(stored),
      // Storage is read as untrusted on every launch, not only across versions.
      merge: (stored, current) => ({ ...current, ...sanitizePersisted(stored) }),
    },
  ),
);
