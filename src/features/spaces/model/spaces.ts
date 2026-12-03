/** The space every chat and document belongs to until the user picks another. */
export const GENERAL_SPACE_ID = 'space_general';

const SPACE_DOT_PALETTE = [
  '#b45309',
  '#0f766e',
  '#4b6584',
  '#be123c',
  '#4d7c0f',
  '#0369a1',
] as const;

function hashSpaceId(id: string): number {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i += 1) {
    hash ^= id.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return hash >>> 0;
}

/** A space's accent as lowercase `#rgb`/`#rrggbb`, or null when it is not a hex color. */
export const normalizeHexColor = (value: string | null | undefined): string | null => {
  if (!value) return null;
  const trimmed = value.trim();
  if (!trimmed) return null;
  const candidate = trimmed.startsWith('#') ? trimmed : `#${trimmed}`;
  const isHex = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/.test(candidate);
  return isHex ? candidate.toLowerCase() : null;
};

/** Deterministic dot colour for a space, independent of list position. */
export const spaceGlyphColor = (space: { id: string; accentColor?: string | null }): string => {
  const normalized = normalizeHexColor(space.accentColor);
  if (normalized) return normalized;
  if (space.id === GENERAL_SPACE_ID) return 'hsl(var(--text-tertiary))';
  return SPACE_DOT_PALETTE[hashSpaceId(space.id) % SPACE_DOT_PALETTE.length];
};

/** Non-archived spaces in canonical display order. */
export const openSpacesInOrder = <
  T extends { isArchived?: boolean; sortOrder?: number; name: string },
>(
  spaces: readonly T[],
): T[] =>
  [...spaces]
    .filter((space) => !space.isArchived)
    .sort((a, b) => (a.sortOrder ?? 0) - (b.sortOrder ?? 0) || a.name.localeCompare(b.name));

/** The tools a space turns on for its new turns, as `toolPreferencesJson` holds them. */
export interface SpaceToolPreferences {
  knowledgeBase: boolean;
  strictSources: boolean;
  webSearch: boolean;
  deepResearchMode: boolean;
  enabledTools: string[];
}

export const buildSpaceToolPreferencesJson = ({
  knowledgeBase,
  strictSources = false,
  webSearch,
  deepResearchMode,
}: {
  knowledgeBase: boolean;
  strictSources?: boolean;
  webSearch: boolean;
  deepResearchMode: boolean;
}): string =>
  JSON.stringify({
    knowledgeBase,
    strictSources,
    webSearch,
    deepResearchMode,
    enabledTools: webSearch ? ['web_search', 'fetch_url_content'] : [],
  });

export const parseSpaceToolPreferences = (raw: string | null): SpaceToolPreferences => {
  if (!raw) {
    return { knowledgeBase: false, strictSources: false, webSearch: false, deepResearchMode: false, enabledTools: [] };
  }

  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const knowledgeBase =
      typeof parsed.knowledgeBase === 'boolean'
        ? parsed.knowledgeBase
        : (typeof parsed.knowledge_base === 'boolean' ? parsed.knowledge_base : false);
    const strictSources =
      typeof parsed.strictSources === 'boolean'
        ? parsed.strictSources
        : (typeof parsed.strict_sources === 'boolean' ? parsed.strict_sources : false);
    const webSearch =
      typeof parsed.webSearch === 'boolean'
        ? parsed.webSearch
        : (typeof parsed.web_search === 'boolean' ? parsed.web_search : false);
    const deepResearchMode =
      typeof parsed.deepResearchMode === 'boolean'
        ? parsed.deepResearchMode
        : (typeof parsed.deep_research_mode === 'boolean' ? parsed.deep_research_mode : false);
    const enabledToolsRaw =
      (Array.isArray(parsed.enabledTools) ? parsed.enabledTools : undefined) ??
      (Array.isArray(parsed.enabled_tools) ? parsed.enabled_tools : undefined);
    const enabledTools = enabledToolsRaw
      ? [...new Set(enabledToolsRaw.filter((tool): tool is string => typeof tool === 'string').map((tool) => tool.trim()).filter(Boolean))]
      : (webSearch ? ['web_search', 'fetch_url_content'] : []);

    return { knowledgeBase, strictSources, webSearch, deepResearchMode, enabledTools };
  } catch {
    return { knowledgeBase: false, strictSources: false, webSearch: false, deepResearchMode: false, enabledTools: [] };
  }
};

/**
 * A name none of `taken` uses, ignoring case. A blank request becomes
 * "`base` N" after the last one; a taken name gets " 2", " 3", … appended.
 */
export const uniqueName = (requested: string, taken: readonly string[], base: string): string => {
  const used = new Set(taken.map((name) => name.toLowerCase()));
  const name = requested.trim();
  if (!name) {
    let index = taken.length + 1;
    while (used.has(`${base} ${index}`.toLowerCase())) index += 1;
    return `${base} ${index}`;
  }
  if (!used.has(name.toLowerCase())) return name;
  let suffix = 2;
  while (used.has(`${name} ${suffix}`.toLowerCase())) suffix += 1;
  return `${name} ${suffix}`;
};
