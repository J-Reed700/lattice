export const WORKSPACE_SURFACE_IDS = [
  'home',
  'search',
  'files',
  'journals',
  'chat',
  'references',
  'explorer',
  'studio',
  'review',
  'compare',
] as const;

export type WorkspaceSurfaceId = (typeof WORKSPACE_SURFACE_IDS)[number];

export interface WorkspaceSurfaceMeta {
  id: WorkspaceSurfaceId;
  /** Primary display label used in pane headers and command palette. */
  label: string;
  /** Route path for this surface. */
  path: string;
  /** Title shown in secondary desktop windows. */
  windowTitle: string;
  /** Extra search aliases for the command palette. */
  keywords: readonly string[];
}

export const WORKSPACE_SURFACES: readonly WorkspaceSurfaceMeta[] = [
  {
    id: 'chat',
    label: 'Chat',
    path: '/chat',
    windowTitle: 'Lattice — Chat',
    keywords: ['chat', 'conversation', 'assistant', 'ai'],
  },
  {
    id: 'journals',
    label: 'Journals',
    path: '/journals',
    windowTitle: 'Lattice — Journals',
    keywords: ['journals', 'journal', 'daily', 'notes'],
  },
  {
    id: 'references',
    label: 'References',
    path: '/references',
    windowTitle: 'Lattice — References',
    keywords: ['references', 'inbox', 'bookmarks', 'passages'],
  },
  {
    id: 'explorer',
    label: 'Explorer',
    path: '/explorer',
    windowTitle: 'Lattice — Explorer',
    keywords: ['explorer', 'code', 'folders', 'repository'],
  },
  {
    id: 'review',
    label: 'Review',
    path: '/review',
    windowTitle: 'Lattice — Review',
    keywords: ['review', 'git', 'diff', 'changes'],
  },
  {
    id: 'search',
    label: 'Search',
    path: '/search',
    windowTitle: 'Lattice — Search',
    keywords: ['search', 'find', 'query'],
  },
  {
    id: 'studio',
    label: 'Studio',
    path: '/studio',
    windowTitle: 'Lattice — Studio',
    keywords: ['studio', 'learning', 'courses', 'flashcards'],
  },
  {
    id: 'compare',
    label: 'Compare',
    path: '/compare',
    windowTitle: 'Lattice — Compare',
    keywords: ['compare', 'documents', 'diff'],
  },
  {
    id: 'files',
    label: 'Files',
    path: '/files',
    windowTitle: 'Lattice — Files',
    keywords: ['files', 'library', 'documents', 'vault'],
  },
  {
    id: 'home',
    label: 'Home',
    path: '/home',
    windowTitle: 'Lattice — Home',
    keywords: ['home', 'dashboard', 'overview'],
  },
] as const;

const SURFACE_MAP = new Map<WorkspaceSurfaceId, WorkspaceSurfaceMeta>(
  WORKSPACE_SURFACES.map((surface) => [surface.id, surface]),
);

export const MIN_SPLIT_RATIO = 0.25;
export const MAX_SPLIT_RATIO = 0.75;
export const DEFAULT_SPLIT_RATIO = 0.5;
export const WORKSPACE_WINDOW_LABEL_PREFIX = 'workspace-';

export function isWorkspaceSurfaceId(value: string): value is WorkspaceSurfaceId {
  return SURFACE_MAP.has(value as WorkspaceSurfaceId);
}

export function getWorkspaceSurface(id: WorkspaceSurfaceId): WorkspaceSurfaceMeta {
  const surface = SURFACE_MAP.get(id);
  if (!surface) {
    throw new Error(`Unknown workspace surface: ${id}`);
  }
  return surface;
}

/**
 * Resolves a router pathname (e.g. `/journals`, `/daily`, `/review?id=1`) to a
 * supported workspace surface id, or `null` for non-splittable routes such as
 * `/settings` or `/ingest`.
 */
export function resolveSurfaceFromPathname(pathname: string): WorkspaceSurfaceId | null {
  const cleanPath = pathname.split(/[?#]/, 1)[0] ?? '';
  const firstSegment = cleanPath.split('/').filter(Boolean)[0] ?? '';
  if (!firstSegment) return 'journals';
  if (firstSegment === 'daily') return 'journals';
  return isWorkspaceSurfaceId(firstSegment) ? firstSegment : null;
}

/**
 * Picks a sensible companion surface when opening a split pane from a primary
 * route so the user gets two complementary views side by side.
 */
export function defaultSecondarySurface(primaryPathname: string): WorkspaceSurfaceId {
  const primary = resolveSurfaceFromPathname(primaryPathname);
  return primary === 'chat' ? 'journals' : 'chat';
}

/**
 * Clamps a split ratio (primary pane fraction) into a usable range.
 * Non-finite inputs fall back to the balanced 50/50 default.
 */
export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return DEFAULT_SPLIT_RATIO;
  const clamped = Math.min(MAX_SPLIT_RATIO, Math.max(MIN_SPLIT_RATIO, ratio));
  return Math.round(clamped * 1000) / 1000;
}

/**
 * Normalizes an internal app route for secondary windows. Rejects external URLs
 * or protocol-relative paths so windows can only open local Lattice routes.
 */
export function sanitizeWorkspaceRoute(route: string): string {
  const trimmed = route.trim();
  if (!trimmed.startsWith('/') || trimmed.startsWith('//') || /[\\\r\n\0]/.test(trimmed)) {
    return '/journals';
  }
  return trimmed;
}

/**
 * Builds a Tauri v2 window label guaranteed to match the `workspace-*`
 * capability glob and safe alphanumeric/hyphen characters.
 */
export function buildWorkspaceWindowLabel(slug: string, uniqueToken: string): string {
  const cleanSlug = slug
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '') || 'view';
  const cleanToken = uniqueToken
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '')
    .slice(0, 16) || '1';
  return `${WORKSPACE_WINDOW_LABEL_PREFIX}${cleanSlug}-${cleanToken}`;
}
