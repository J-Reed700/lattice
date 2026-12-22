import { useEffect, useRef, useState } from 'react';

import { Brain, Check } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { useLearningRecallV2, useReviewLearningRecallCard } from '@/features/learning/portability/useLearningPortability';
import { isMiss, MAX_ATTEMPTS, RELEARN_GAP } from '@/features/learning/recall/flashcards/retrieval';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import type { LearningRecallCardDto, StudyRating } from '@/lib/bindings';

/** A warm-up is short: a few ideas, not a review session. */
export const WARM_UP_CARDS = 3;

const RATINGS: { rating: StudyRating; label: string }[] = [
  { rating: 'again', label: 'Forgot' },
  { rating: 'hard', label: 'Hard' },
  { rating: 'good', label: 'Good' },
  { rating: 'easy', label: 'Easy' },
];

function newId() { return globalThis.crypto.randomUUID(); }

/** The active cards due now, longest overdue first: the warm-up's queue. */
export function warmUpQueue(cards: LearningRecallCardDto[], now = Date.now()): string[] {
  return cards
    .filter((card) => !card.suspended && card.scheduler.dueAt <= now)
    .sort((a, b) => a.scheduler.dueAt - b.scheduler.dueAt)
    .slice(0, WARM_UP_CARDS)
    .map((card) => card.id);
}

/** The warm-up's place: the cards still to answer, next first, and each card's attempts so far. */
export interface WarmUp {
  pending: string[];
  total: number;
  tries: Record<string, number>;
}

export function startWarmUp(ids: string[]): WarmUp {
  return { pending: ids, total: ids.length, tries: {} };
}

/**
 * The warm-up after the current card was answered. A missed card comes back
 * after the others, as in a study session (successive relearning: Rawson &
 * Dunlosky), until it is recalled once or has had its attempts.
 */
export function answerWarmUp(warmUp: WarmUp, rating: StudyRating): WarmUp {
  const [current, ...rest] = warmUp.pending;
  if (!current) return warmUp;
  const tried = (warmUp.tries[current] ?? 0) + 1;
  const tries = { ...warmUp.tries, [current]: tried };
  if (!isMiss(rating) || tried >= MAX_ATTEMPTS) return { ...warmUp, pending: rest, tries };
  const at = Math.min(RELEARN_GAP, rest.length);
  return { ...warmUp, pending: [...rest.slice(0, at), current, ...rest.slice(at)], tries };
}

function masked(card: LearningRecallCardDto) {
  return card.content.clozeDeletions.filter(Boolean).reduce((text, deletion) => text.split(deletion).join('＿＿＿'), card.content.prompt);
}

/**
 * The warm-up before a lesson (learning science lessons §3.1): a few review
 * cards that are due, answered from memory before new material. Spaced
 * retrieval is what keeps earlier ideas, and mixing them in before the new
 * lesson asks the learner to tell ideas apart. Each rating feeds the card's
 * FSRS schedule exactly as a review in Recall does.
 */
export function LessonWarmUp({ programId }: { programId: string }) {
  const recall = useLearningRecallV2(programId);
  const review = useReviewLearningRecallCard(programId);
  // Fixed when the lesson opens, so a reviewed card does not shuffle the rest.
  const [queue, setQueue] = useState<WarmUp | null>(null);
  const [revealed, setRevealed] = useState(false);
  const [choice, setChoice] = useState<number | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [error, setError] = useState<string>();
  const reviewIds = useRef<Record<string, string>>({});

  useEffect(() => {
    if (queue === null && recall.data) setQueue(startWarmUp(warmUpQueue(recall.data.cards)));
  }, [queue, recall.data]);

  if (dismissed || !queue?.total) return null;
  const due = recall.data?.cards.filter((card) => !card.suspended && card.scheduler.dueAt <= Date.now()).length ?? 0;
  // The card as last saved, so a card that comes back sends its new review count.
  const card = recall.data?.cards.find((candidate) => candidate.id === queue.pending[0]);
  const finished = queue.pending.length === 0 || !card;
  const done = queue.total - new Set(queue.pending).size;
  const again = card ? (queue.tries[card.id] ?? 0) > 0 : false;
  const relearned = Object.values(queue.tries).some((tries) => tries > 1);

  const rate = async (rating: StudyRating) => {
    if (!card) return;
    // A card that comes back is a new review, so its attempt is in the key.
    const key = `${card.id}:${queue.tries[card.id] ?? 0}:${rating}:${choice ?? ''}`;
    reviewIds.current[key] ??= newId();
    setError(undefined);
    try {
      await review.mutateAsync({ reviewId: reviewIds.current[key], programId, cardId: card.id, expectedReviewCount: card.scheduler.reviewCount, rating, selectedOption: card.format === 'multiple_choice' ? choice : null });
      setQueue((current) => (current ? answerWarmUp(current, rating) : current));
      setRevealed(false);
      setChoice(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'This review could not be saved.');
    }
  };

  return (
    <section aria-labelledby="warm-up-heading" className="mb-6 max-w-[780px] rounded-xl border border-border-subtle bg-surface p-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2">
          <Brain size={16} className="text-accent" aria-hidden="true" />
          <h4 id="warm-up-heading" className="text-sm font-medium text-text-primary">Warm up from memory</h4>
          {!finished && <span className="text-xs text-text-muted">{again ? 'Back again' : `${done + 1} of ${queue.total}`}</span>}
        </div>
        <button type="button" onClick={() => setDismissed(true)} className="text-xs text-text-secondary underline underline-offset-2 hover:text-text-primary">
          {finished ? 'Close' : 'Skip for now'}
        </button>
      </div>
      {finished ? (
        <p role="status" className="mt-3 flex items-center gap-2 text-sm text-text-secondary">
          <Check size={14} className="text-success-fg" /> Warmed up.{relearned ? ' Each one you missed came back until you recalled it.' : ''} {due > 0 ? `${due} more ${due === 1 ? 'idea waits' : 'ideas wait'} in Recall.` : 'Nothing else is due.'}
        </p>
      ) : (
        <>
          <p className="mt-1 text-xs leading-5 text-text-secondary">{again ? 'You missed this one a moment ago. Try it from memory once more before revealing.' : 'A few earlier ideas that are due. Answer in your head before revealing; recalling them now keeps them.'}</p>
          <div className="studio-lesson-prose mt-4"><MarkdownViewer content={card.format === 'cloze' ? masked(card) : card.content.prompt} /></div>
          {card.format === 'multiple_choice' && !revealed && (
            <fieldset className="mt-3 space-y-2">
              <legend className="sr-only">Choose an answer</legend>
              {card.content.options.map((option, index) => (
                <label key={`${card.id}:${index}`} className={`flex cursor-pointer items-start gap-2.5 rounded-lg border px-3 py-2 text-sm transition-colors ${choice === index ? 'border-accent bg-accent-muted/25 ring-1 ring-accent/20' : 'border-border-subtle hover:border-border-default'}`}>
                  <input type="radio" name={`warm-up-${card.id}`} checked={choice === index} onChange={() => setChoice(index)} className="mt-0.5 h-4 w-4 shrink-0 appearance-none rounded-full border border-border-strong bg-surface transition-colors checked:border-[5px] checked:border-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring" />
                  <span>{option}</span>
                </label>
              ))}
            </fieldset>
          )}
          {!revealed ? (
            <Button variant="outline" type="button" disabled={card.format === 'multiple_choice' && choice === null} onClick={() => setRevealed(true)} className="studio-button studio-button-primary mt-4 disabled:opacity-50">
              Reveal the answer
            </Button>
          ) : (
            <div className="mt-4 border-t border-border-subtle pt-4" aria-live="polite">
              {card.format === 'multiple_choice' && card.content.correctOptionIndex != null && (
                <p className="mb-2 text-sm text-text-secondary">{choice === card.content.correctOptionIndex ? 'Your choice is right.' : `The answer is: ${card.content.options[card.content.correctOptionIndex]}`}</p>
              )}
              <div className="studio-lesson-prose mt-0"><MarkdownViewer content={card.content.answer} /></div>
              {card.content.explanation && <div className="studio-lesson-prose mt-2 text-sm"><MarkdownViewer content={card.content.explanation} /></div>}
              {card.format === 'multiple_choice' ? (
                <Button variant="outline" type="button" disabled={review.isPending} onClick={() => void rate(choice === card.content.correctOptionIndex ? 'good' : 'again')} className="studio-button studio-button-primary mt-4">
                  {review.isPending ? 'Saving…' : 'Next'}
                </Button>
              ) : (
                <div className="mt-4">
                  <p className="text-xs text-text-muted">How well did you recall it?</p>
                  <div className="mt-2 flex flex-wrap gap-2" role="group" aria-label="How well did you recall it?">
                    {RATINGS.map(({ rating, label }) => (
                      <Button key={rating} variant="outline" type="button" disabled={review.isPending} onClick={() => void rate(rating)} className="studio-button disabled:opacity-50">{label}</Button>
                    ))}
                  </div>
                </div>
              )}
              {error && <p role="alert" className="mt-2 text-xs text-danger-fg">{error} Choose again to retry; nothing is saved twice.</p>}
            </div>
          )}
        </>
      )}
    </section>
  );
}
