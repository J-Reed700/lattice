import { useCallback } from 'react';

import { useSpaceMutations, useSpacesQuery } from '@/features/spaces/api/queries';
import { buildSpaceToolPreferencesJson, uniqueName } from '@/features/spaces/model/spaces';
import { toast } from '@/stores/toastStore';
import type { ConversationSpaceDto } from '@/types';

/**
 * Shared space-creation workflow: enforces unique names across all spaces
 * (including archived ones), applies default tool preferences, and surfaces
 * consistent success/error toasts.
 */
export function useCreateSpace(existingSpaces?: readonly ConversationSpaceDto[]) {
  const { data: queriedSpaces } = useSpacesQuery(existingSpaces === undefined);
  const mutations = useSpaceMutations();

  const createSpace = useCallback(
    async (requestedName: string): Promise<ConversationSpaceDto | null> => {
      const allSpaces = existingSpaces ?? queriedSpaces ?? [];
      const name = uniqueName(
        requestedName,
        allSpaces.map((space) => space.name),
        'Space',
      );
      try {
        const created = await mutations.create.mutateAsync({
          name,
          description: null,
          icon: null,
          accentColor: null,
          spacePrompt: null,
          toolPreferencesJson: buildSpaceToolPreferencesJson({
            knowledgeBase: false,
            strictSources: false,
            webSearch: false,
            deepResearchMode: false,
          }),
        });
        toast.success('Space created', { message: name });
        return created;
      } catch (error) {
        toast.error("Couldn't create space", {
          message: error instanceof Error ? error.message : String(error),
        });
        return null;
      }
    },
    [existingSpaces, mutations.create, queriedSpaces],
  );

  return {
    createSpace,
    isCreatingSpace: mutations.create.isPending,
  };
}
