import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import type { DocumentMetadata } from '@/types';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { lensesChanged, reviewListed } from './invalidation';
import { gitReviewKeys } from './keys';

import type { ReviewLensDto, SavedReviewLensDto, SaveReviewLensInputDto } from './reviewTypes';

const LOCAL_READ = { retry: false } as const;

/** Saved reusable review lenses, ordered by position. */
export function useReviewLenses(enabled = true) {
  const api = useApi();
  return useQuery<SavedReviewLensDto[], ApiError>({
    queryKey: gitReviewKeys.lenses,
    queryFn: async () => unwrapApiResult(await api.gitReviewLenses()),
    enabled,
    staleTime: 30_000,
    ...LOCAL_READ,
  });
}

/** Updates a review's active lens and refreshes the review and review lists. */
export function useSetReviewLens() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.GitReviewDto, ApiError, { reviewId: string; lens: ReviewLensDto }>({
    mutationFn: async ({ reviewId, lens }) => unwrapApiResult(await api.gitReviewSetLens(reviewId, lens)),
    onSuccess: (updated) => {
      client.setQueryData(gitReviewKeys.review(updated.id), updated);
      void reviewListed(client, updated.id);
    },
  });
}

/** Creates or updates a saved reusable review lens. */
export function useSaveReviewLens() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<SavedReviewLensDto, ApiError, SaveReviewLensInputDto>({
    mutationFn: async (input) => unwrapApiResult(await api.gitReviewSaveLens(input)),
    onSuccess: () => lensesChanged(client),
  });
}

/** Deletes a saved reusable review lens. */
export function useDeleteReviewLens() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, ApiError, string>({
    mutationFn: async (id) => {
      unwrapApiResult(await api.gitReviewDeleteLens(id));
    },
    onSuccess: () => lensesChanged(client),
  });
}

/** Lists documents in the user's Lattice Library for the Document Review picker. */
export function useLibraryDocuments(enabled = true) {
  const api = useApi();
  return useQuery<DocumentMetadata[], ApiError>({
    queryKey: gitReviewKeys.libraryDocuments,
    queryFn: async () => unwrapApiResult(await api.listAllDocuments()),
    enabled,
    staleTime: 15_000,
    ...LOCAL_READ,
  });
}
