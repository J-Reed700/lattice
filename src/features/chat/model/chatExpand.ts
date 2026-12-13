/**
 * Three-stage chat expansion cycle shared across Explorer, Review, and Studio:
 * - `compact`: normal docked chat column width
 * - `half`: halfway expanded (~50% split width)
 * - `wide`: full widescreen across the workspace
 *
 * Clicking the expand button advances `compact -> half -> wide -> compact`.
 */
export type ChatExpandStage = 'compact' | 'half' | 'wide';

export const CHAT_EXPAND_STAGES = ['compact', 'half', 'wide'] as const;

export const DEFAULT_CHAT_EXPAND_STAGE: ChatExpandStage = 'compact';

const NEXT_CHAT_EXPAND_STAGE: Record<ChatExpandStage, ChatExpandStage> = {
  compact: 'half',
  half: 'wide',
  wide: 'compact',
};

/** Pure transition helper for the 3-stage chat expand cycle. */
export function cycleChatExpandStage(stage: ChatExpandStage): ChatExpandStage {
  return NEXT_CHAT_EXPAND_STAGE[stage];
}

export function isChatExpanded(stage: ChatExpandStage): boolean {
  return stage !== 'compact';
}

export function isChatWidescreen(stage: ChatExpandStage): boolean {
  return stage === 'wide';
}

/** Accessible label / tooltip describing the next action for each stage. */
export const CHAT_EXPAND_ACTION_LABEL: Record<ChatExpandStage, string> = {
  compact: 'Expand chat halfway',
  half: 'Expand chat to widescreen',
  wide: 'Collapse chat',
};

export function chatExpandActionLabel(stage: ChatExpandStage): string {
  return CHAT_EXPAND_ACTION_LABEL[stage];
}

/**
 * Target pixel width for the `half` (50% split) stage inside a row of
 * `rowWidth` pixels, clamped to `[min, Math.max(min, max)]`. Falls back to
 * `fallback` when the container width has not been measured yet.
 */
export function halfChatWidthPx(rowWidth: number, min: number, max: number, fallback: number): number {
  const upper = Math.max(min, max);
  const raw = rowWidth > 0 ? Math.round(rowWidth * 0.5) : fallback;
  return Math.round(Math.min(upper, Math.max(min, raw)));
}
