import type { DiffViewMemory } from './DiffView';
import type { ColumnChoices } from './FileColumn';

/**
 * What the strip remembers of its columns: where each was scrolled to and which
 * unchanged lines it had open, and what the reader chose in it. The page holds
 * it, so it outlives the strip: the map takes the strip away and brings it back.
 */
export interface ColumnKeep {
  memories: Map<string, DiffViewMemory>;
  choices: Map<string, ColumnChoices>;
}

export const createColumnKeep = (): ColumnKeep => ({ memories: new Map(), choices: new Map() });
