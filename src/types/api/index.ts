/**
 * API Types Index
 *
 * Central export point for all API-related types.
 * These types provide strong typing for Tauri IPC commands.
 */

// Settings
export * from './settings';

// Daily Notes
export * from './dailyNotes';

// Cache (re-export specific types to avoid conflict with modelCatalog)
export type { LLMCacheStats } from './cache';

// Mentions
export * from './mentions';

// Files
export * from './files';

// Corpus (type mix, themes, neighbourhood)
export * from './corpus';

// Updates
export * from './updates';

// Metrics
export * from './metrics';

// Backup
export * from './backup';

// Web
export * from './web';

// Batch Jobs (Wave 3)
export * from './batch';

// Credentials (Wave 3)
export * from './credentials';

// Models (Wave 4B)
export * from './models';

// Conversations (Wave 4)
export * from './conversation';

// Watch Folders (Wave 4)
export * from './watch';

// Statistics (Wave 4)
export * from './stats';

// Indexing status
export * from './indexing';

// Passage references
export * from './references';

// Compare
export * from './compare';
