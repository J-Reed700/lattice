import { useEffect, useRef, useState } from 'react';

import { CalendarClock, RotateCcw } from 'lucide-react';

import { PlainError } from '@/components/PlainError';
import { Button } from '@/components/ui/button';
import { checkCardContent, checkCardId } from '@/features/learning/lessons/active/checkReveal';
import { useLearningRecallV2, useReviewLearningRecallCard, useSaveLearningRecallCard } from '@/features/learning/portability/useLearningPortability';
import type { LearningCheckDto, StudyRating } from '@/lib/bindings';

/**
 * How close the learner's own answer came decides the card's first review:
 * a miss comes back soonest. "Easy" is not offered on first sight.
 */
const CLOSENESS: { rating: StudyRating; label: string }[] = [
  { rating: 'again', label: 'Missed it' },
  { rating: 'hard', label: 'Partly' },
  { rating: 'good', label: 'Got it' },
];

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const DAY = 86_400_000;

function newId() { return globalThis.crypto.randomUUID(); }

/** When a scheduled card comes back, in words. */
export function comesBack(dueAt: number, now = Date.now()): string {
  const days = Math.round((dueAt - now) / DAY);
  if (days <= 0) return 'later today';
  if (days === 1) return 'tomorrow';
  if (days < 14) return `in ${days} days`;
  return `on ${new Date(dueAt).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}`;
}

/**
 * Schedules a check as a review card (learning science lessons §3.5): the
 * learner rates how close their answer came, which saves the case as a card if
 * it is not one yet and records its first review, or says when the card comes
 * back. A retry repeats the request it retries, so nothing is saved twice.
 *
 * Everything here belongs to one card: its id, the ids that make a retry the
 * same request, and why a save failed. A rewritten check names another card
 * (`checkCardName`), so the check's view keys this by that name and a rewrite
 * starts it over.
 */
export function CheckScheduling({ programId, lessonId, lessonTitle, section, body, parts, sourceIds }: {
  programId: string;
  lessonId: string;
  lessonTitle: string;
  /** The check's section index in its lesson. */
  section: number;
  /** The check's whole body: a rewritten check names a new card. */
  body: string;
  parts: LearningCheckDto;
  /** The section's cited source versions; the card cites them too. */
  sourceIds: string[];
}) {
  const [cardId, setCardId] = useState<string>();
  const recall = useLearningRecallV2(programId);
  const saveCard = useSaveLearningRecallCard(programId);
  const reviewCard = useReviewLearningRecallCard(programId);
  const [error, setError] = useState<Error>();
  const ids = useRef<{ operation: string; review: Partial<Record<StudyRating, string>> }>({ operation: newId(), review: {} });

  useEffect(() => {
    let current = true;
    checkCardId(lessonId, section, body).then(
      (id) => { if (current) setCardId(id); },
      (cause: unknown) => { if (current) setError(cause instanceof Error ? cause : new Error('This check could not be named as a review card.')); },
    );
    return () => { current = false; };
  }, [lessonId, section, body]);

  const card = recall.data?.cards.find((candidate) => candidate.id === cardId);
  const scheduled = card && card.scheduler.reviewCount > 0 ? card : undefined;
  const pending = saveCard.isPending || reviewCard.isPending;

  const rate = async (rating: StudyRating) => {
    if (!cardId) return;
    setError(undefined);
    try {
      if (!card) {
        await saveCard.mutateAsync({
          operationId: ids.current.operation,
          programId,
          cardId,
          expectedContentRevision: null,
          format: 'question_answer',
          content: checkCardContent(parts),
          sourceVersionIds: [...new Set(sourceIds.filter((id) => UUID.test(id)))],
          changeReason: `From the check in “${lessonTitle}”`,
        });
      }
      const reviewId = ids.current.review[rating] ?? newId();
      ids.current.review[rating] = reviewId;
      await reviewCard.mutateAsync({ reviewId, programId, cardId, expectedReviewCount: 0, rating, selectedOption: null });
    } catch (cause) {
      setError(cause instanceof Error ? cause : new Error('Your rating could not be saved.'));
    }
  };

  return (
    <div className="mt-5 rounded-xl border border-border-subtle bg-surface-sunken/45 p-4">
      {scheduled ? (
        <p role="status" className="flex items-center gap-2 text-xs text-text-secondary">
          <CalendarClock size={14} className="shrink-0 text-accent" />
          In your reviews: this case comes back {comesBack(scheduled.scheduler.dueAt)}.
        </p>
      ) : (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0">
            <p className="text-sm font-medium text-text-primary">How close was your answer?</p>
            <p className="mt-0.5 text-xs leading-5 text-text-secondary">Your rating schedules when this returns from memory.</p>
          </div>
          <div
            className="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface p-0.5"
            role="group"
            aria-label="How close was your answer?"
          >
            {CLOSENESS.map(({ rating, label }) => (
              <Button
                key={rating}
                variant="ghost"
                size="sm"
                type="button"
                disabled={pending || !cardId || recall.isLoading}
                onClick={() => void rate(rating)}
                className="h-7 rounded-md px-2.5 text-xs font-medium text-text-secondary hover:bg-surface-raised hover:text-text-primary disabled:opacity-50"
              >
                {label}
              </Button>
            ))}
          </div>
        </div>
      )}
      {pending && <p role="status" className="mt-2 text-xs text-text-muted">Scheduling…</p>}
      {error && (
        <div className="mt-2 space-y-1">
          <PlainError error={error} className="text-xs text-danger-fg" />
          <p className="flex items-center gap-1 text-xs text-text-muted">
            <RotateCcw size={12} aria-hidden="true" /> Choose again to retry; nothing is saved twice.
          </p>
        </div>
      )}
    </div>
  );
}
