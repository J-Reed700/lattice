import { useCallback, useMemo, useRef } from 'react';

import { useMutation } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type { CritiqueLessonResponseRequestDto, LessonResponseCritiqueDto, LessonResponseDto } from '@/lib/bindings';
import { failureToError } from '@/lib/errorHandling';

/**
 * How a kind of answer words its critique: what the button says before a
 * critique, while one is under way, and once one is shown, and what the card
 * says while one is under way.
 */
export type CritiqueLabels = { idle: string; pending: string; again: string; checking: string };

/** What the card under the answer shows: the critique of the text now written. */
export interface CritiqueCardState {
  critique?: LessonResponseCritiqueDto;
  isPending: boolean;
  /** What the card says while the critique is under way. */
  checking: string;
  error: Error | null;
}

/** The model's critique of what a learner wrote, as its button and its card show it. */
export interface AnswerCritique {
  /** What the button says now. */
  label: string;
  /** Whether there is an answer to send that is not already being judged. */
  canRequest: boolean;
  /** Sends the answer to be judged, when `canRequest`. The backend refuses what it cannot judge, and the card shows why. */
  request: () => void;
  card: CritiqueCardState;
}

/**
 * Asks the model to judge a learner's response. Nothing is saved, so no cached
 * view changes. A request, and the critique it brings, belong to the text it
 * was sent: once the learner edits the response, the card and the button say
 * nothing of it, and the edited text can be sent without waiting for it.
 */
export function useLessonCritique({ programId, lessonId, response, labels }: {
  programId: string;
  lessonId: string;
  /** What the learner wrote and which part of the lesson it answers. */
  response: LessonResponseDto;
  labels: CritiqueLabels;
}): AnswerCritique {
  const api = useApi();
  const { mutate, isPending, data, error, variables } = useMutation({
    mutationFn: async (request: CritiqueLessonResponseRequestDto): Promise<LessonResponseCritiqueDto> => {
      const result = await api.critiqueLessonResponse(request);
      if (!result.ok) throw failureToError(result);
      return result.data;
    },
  });
  const { checking } = labels;
  const written = response.learnerResponse.trim();
  const sameTarget =
    variables?.programId === programId &&
    variables?.lessonId === lessonId &&
    variables?.response.kind === response.kind &&
    (variables?.response.kind !== 'check' || response.kind !== 'check' || variables.response.sectionIndex === response.sectionIndex);
  const judgesWritten = Boolean(sameTarget && variables?.response.learnerResponse.trim() === written);
  const underway = isPending && judgesWritten;
  const canRequest = written !== '' && !underway;

  const latestRef = useRef({ programId, lessonId, response, canRequest });
  latestRef.current = { programId, lessonId, response, canRequest };

  const request = useCallback(() => {
    const latest = latestRef.current;
    if (latest.canRequest) {
      mutate({ programId: latest.programId, lessonId: latest.lessonId, response: latest.response });
    }
  }, [mutate]);

  const label = underway ? labels.pending : judgesWritten && data ? labels.again : labels.idle;
  const card = useMemo<CritiqueCardState>(
    () => (judgesWritten ? { critique: data, isPending: underway, checking, error } : { isPending: false, checking, error: null }),
    [judgesWritten, data, underway, checking, error],
  );

  return useMemo(() => ({
    label,
    canRequest,
    request,
    card,
  }), [label, canRequest, request, card]);
}
