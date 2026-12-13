import { useQuery } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { STUDY_DECKS_KEY } from '@/features/learning/api/learningQueryKeys';
import type { ApiResult } from '@/types';

async function unwrapResult<T>(result: Promise<ApiResult<T>>): Promise<T> {
  const response = await result;
  if (!response.ok) {
    throw new Error(
      typeof response.details?.details === 'string' ? response.details.details : response.error,
    );
  }
  return response.data;
}

export function useFlashcardDecks() {
  const api = useApi();
  return useQuery({
    queryKey: STUDY_DECKS_KEY,
    queryFn: () => unwrapResult(api.listStudyDecks()),
    refetchInterval: 60_000,
  });
}
