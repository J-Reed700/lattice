import type { QueryClient } from '@tanstack/react-query';

export const MEMORY_ROOT_QUERY_KEY = ['memory'] as const;

/**
 * Invalidates every view of a memory: the Memory page, the in-chat drawers, and
 * who outside Lattice can read it.
 */
export async function invalidateAllMemoryQueries(queryClient: QueryClient): Promise<void> {
  await Promise.all([
    queryClient.invalidateQueries({ queryKey: MEMORY_ROOT_QUERY_KEY }),
    queryClient.invalidateQueries({ queryKey: ['conversationMemory'] }),
    queryClient.invalidateQueries({ queryKey: ['conversationKnowledge'] }),
    queryClient.invalidateQueries({ queryKey: ['hubProposals'] }),
    queryClient.invalidateQueries({ queryKey: ['hub', 'vaults'] }),
    queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] }),
  ]);
}
