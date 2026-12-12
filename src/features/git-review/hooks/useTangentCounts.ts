import { useMemo } from 'react';

import { useCodeTangentSummaries } from '@/features/code-tangents';

import { tangentCountOf, tangentCounts, type RoundRevisions } from '../model/tangents';

/**
 * How many tangents a file has that belong in the round, for the tiles of the
 * file list and the map: a renamed file's old version counts those under the
 * name it had. One read of the repository's counts serves every tile.
 */
export function useTangentCounts(
  root: string | null,
  round: RoundRevisions | undefined,
): (file: { path: string; oldPath: string | null }) => number {
  const { summaries } = useCodeTangentSummaries(root);
  return useMemo(() => {
    const counts = tangentCounts(summaries, round);
    return (file) => tangentCountOf(counts, file);
  }, [summaries, round]);
}
