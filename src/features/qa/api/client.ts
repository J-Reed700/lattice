import { apiCall } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';
import type { ChatStarters } from '@/types/api/chatStarters';

export const qaApi = {
  /**
   * Three corpus-derived questions for the Chat empty state, drawn from the
   * documents `spaceId` can see. A null space means General.
   * Returns an empty `starters` array when no model could produce them —
   * the empty state renders no questions rather than inventing any.
   */
  generateChatStarters: async (
    spaceId?: string | null,
  ): Promise<ApiResult<ChatStarters>> =>
    apiCall('generate_chat_starters', {
      spaceId: spaceId ?? null,
    }),
};
