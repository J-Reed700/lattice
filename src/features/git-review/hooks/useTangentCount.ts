import { useMemo } from 'react';

import { useCodeTangents } from '@/features/code-tangents';

import { tangentsInRound, type RoundRevisions } from '../model/tangents';

/**
 * How many tangents a file has that belong in the round, for its tile in the
 * file list and on the map. Each file asks for its own, as a column does; the
 * count does not tell whether the lines of a tangent on the files on disk have
 * since moved, which the column, with the text in hand, does.
 */
export function useTangentCount(root: string | null, path: string, round: RoundRevisions | undefined): number {
  const { tangents } = useCodeTangents(root, path);
  return useMemo(
    () => (round ? tangentsInRound(tangents, round, { base: null, head: null }).length : tangents.length),
    [round, tangents],
  );
}
