/**
 * The last learning work refused because the Learning model's window was too
 * small. Read whenever Settings → Downloaded mounts, which is where a refused
 * lesson sends the user, and again when the Learning model finishes warming
 * up (useModelWarmupListener).
 */
export const LEARNING_WINDOW_SHORTFALL_QUERY_KEY = ['learning-window-shortfall'] as const;
