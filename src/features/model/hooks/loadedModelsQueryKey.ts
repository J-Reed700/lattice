/**
 * The models loaded right now. Invalidated when a turn pins its model, which
 * is when a model may just have loaded, or loaded on the CPU, and when a role
 * finishes warming up (useModelWarmupListener).
 */
export const LOADED_MODELS_QUERY_KEY = ['loaded-models'] as const;
