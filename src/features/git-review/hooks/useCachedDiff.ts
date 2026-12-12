import { useQuery } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';

import { fileDiffQueryOptions, type FileDiffArgs } from '../api/queries';

/**
 * A file's diff if it has already been read, and nothing otherwise: it never
 * asks. The map and the file list draw a file's changes from it when the
 * reader has been there, and fall back to the file's size until they have;
 * reading two hundred diffs to draw two hundred thumbnails would be the cost
 * the columns are virtualized to avoid.
 */
export function useCachedDiff(args: FileDiffArgs): Wire.FileDiffDto | undefined {
  const api = useApi();
  return useQuery({ ...fileDiffQueryOptions(args, api), enabled: false }).data;
}
