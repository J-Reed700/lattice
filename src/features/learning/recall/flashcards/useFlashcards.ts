import { useMutation, useMutationState, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { fetchLibraryDocuments, LIBRARY_DOCUMENTS_QUERY_KEY } from '@/features/files/hooks/useLibraryDocumentsQuery';
import { invalidateRecallChanged } from '@/features/learning/api/learningInvalidation';
import {
  STUDY_CONVERSATION_GENERATION_KEY,
  STUDY_DECKS_KEY,
  STUDY_DOCUMENT_GENERATION_KEY,
  STUDY_GENERATION_ROOT,
  studyDeckKey,
} from '@/features/learning/api/learningQueryKeys';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type {
  AddStudyCardRequestDto,
  CreateInterviewStudyDeckRequestDto,
  CreateStudyDeckRequestDto,
  GenerateConversationStudyDeckRequestDto,
  GenerateStudyDeckRequestDto,
  ReviewStudyCardRequestDto,
  SetStudyCardFormatRequestDto,
  SetStudyCardSuspendedRequestDto,
  SetStudyDeckTargetRequestDto,
} from '@/lib/bindings';
import { toast } from '@/stores/toastStore';
import type { ApiResult } from '@/types';

type FlashcardGeneration = {
  id: number;
  status: 'pending' | 'error';
  error?: string;
} & ({ kind: 'documents'; request: GenerateStudyDeckRequestDto } | { kind: 'conversation'; request: GenerateConversationStudyDeckRequestDto });
async function data<T>(result: Promise<ApiResult<T>>): Promise<T> {
  const response = await result;
  if (!response.ok) throw new Error(typeof response.details?.details === 'string' ? response.details.details : response.error);
  return response.data;
}
export function useFlashcardDecks() {
  const api = useApi();
  return useQuery({ queryKey: STUDY_DECKS_KEY, queryFn: () => data(api.listStudyDecks()), refetchInterval: 60_000 });
}
export function useFlashcardDeck(id: string | null) {
  const api = useApi();
  return useQuery({ queryKey: studyDeckKey(id), queryFn: () => data(api.getStudyDeck(id!)), enabled: Boolean(id) });
}
export function useFlashcardDocuments() {
  const api = useApi();
  return useQuery({
    queryKey: LIBRARY_DOCUMENTS_QUERY_KEY,
    queryFn: () => fetchLibraryDocuments(api),
    staleTime: 15_000,
  });
}
export function useGenerateFlashcardDeck() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationKey: STUDY_DOCUMENT_GENERATION_KEY,
    gcTime: Infinity,
    mutationFn: (request: GenerateStudyDeckRequestDto) => data(api.generateStudyDeck(request)),
    onSuccess: (deck) => { client.setQueryData(studyDeckKey(deck.id), deck); void invalidateRecallChanged(client); toast.success(`${deck.title} is ready`, { message: 'Saved in Studio → Flashcards.' }); },
  });
}
export function useGenerateConversationFlashcardDeck() {
  const api = useApi();
  const client = useQueryClient();
  const navigate = useAppNavigate();
  return useMutation({
    mutationKey: STUDY_CONVERSATION_GENERATION_KEY,
    gcTime: Infinity,
    mutationFn: (request: GenerateConversationStudyDeckRequestDto) => data(api.generateConversationStudyDeck(request)),
    onSuccess: (deck) => { client.setQueryData(studyDeckKey(deck.id), deck); void invalidateRecallChanged(client); toast.success(`${deck.title} is ready`, { message: 'Every verified claim and its citations are saved in Studio → Flashcards.', action: { label: 'Open deck', onClick: () => { void navigate(`/studio?deck=${encodeURIComponent(deck.id)}`); } } }); },
  });
}
// The mutation cache belongs to the app, so navigating away does not lose an
// in-flight request or its failure. Saved decks remain canonical in the backend.
export function useFlashcardGenerations() {
  return useMutationState({
    filters: { mutationKey: STUDY_GENERATION_ROOT, predicate: mutation => mutation.state.status === 'pending' || mutation.state.status === 'error' },
    select: (mutation): FlashcardGeneration => {
      const request = mutation.state.variables as GenerateStudyDeckRequestDto | GenerateConversationStudyDeckRequestDto;
      const shared = { id: mutation.mutationId, status: mutation.state.status as 'pending' | 'error', error: mutation.state.error?.message };
      return 'conversationId' in request
        ? { ...shared, request, kind: 'conversation' }
        : { ...shared, request, kind: 'documents' };
    },
  });
}
export function useDismissFlashcardGeneration() {
  const client = useQueryClient();
  return (id: number) => {
    const cache = client.getMutationCache();
    const mutation = cache.getAll().find(item => item.mutationId === id);
    if (mutation && mutation.state.status !== 'pending') cache.remove(mutation);
  };
}
export function useReviewFlashcard() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({ mutationFn: (request: ReviewStudyCardRequestDto) => data(api.reviewStudyCard(request)), onSuccess: () => invalidateRecallChanged(client) });
}
export function useDeleteFlashcardDeck() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({ mutationFn: (id: string) => data(api.deleteStudyDeck(id)), onSuccess: () => invalidateRecallChanged(client) });
}
export function useSetFlashcardDeckTarget() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: SetStudyDeckTargetRequestDto) => data(api.setStudyDeckTarget(request)),
    onSuccess: (deck) => { client.setQueryData(studyDeckKey(deck.id), deck); return invalidateRecallChanged(client); },
  });
}
/** Makes a recall deck from an interview activity; the caller decides where it opens. */
export function useCreateInterviewDeck() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: CreateInterviewStudyDeckRequestDto) => data(api.createInterviewStudyDeck(request)),
    onSuccess: (deck) => {
      client.setQueryData(studyDeckKey(deck.id), deck);
      void invalidateRecallChanged(client);
    },
  });
}
export function useCreateFlashcardDeck() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: CreateStudyDeckRequestDto) => data(api.createStudyDeck(request)),
    onSuccess: (deck) => {
      client.setQueryData(studyDeckKey(deck.id), deck);
      void invalidateRecallChanged(client);
    },
  });
}
export function useAddFlashcard() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: AddStudyCardRequestDto) => data(api.addStudyCard(request)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
export function useDeleteFlashcard() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => data(api.deleteStudyCard(id)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
export function useSetFlashcardFormat() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: SetStudyCardFormatRequestDto) => data(api.setStudyCardFormat(request)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
export function useSetFlashcardSuspended() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: SetStudyCardSuspendedRequestDto) => data(api.setStudyCardSuspended(request)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
export function useResetFlashcardProgress() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => data(api.resetStudyCardProgress(id)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
