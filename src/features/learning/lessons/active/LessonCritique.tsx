import { Sparkles } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { useLessonAnswerCritique } from '@/features/learning/lessons/active/LessonAnswer';
import { LessonCritiqueCard } from '@/features/learning/lessons/active/LessonCritiqueCard';

/**
 * The button that has the model judge what the learner wrote, for the
 * section's footer. It renders nothing until the critique applies to the answer.
 */
export function LessonCritiqueAction() {
  const critique = useLessonAnswerCritique();
  if (!critique) return null;
  return (
    <Button type="button" variant="ghost" size="sm" disabled={!critique.canRequest} onClick={critique.request}>
      <Sparkles className="text-accent" aria-hidden="true" />
      {critique.label}
    </Button>
  );
}

/**
 * The model's critique of the learner's answer, shown under the answer. Its
 * live region is mounted once the critique applies, which is when the course
 * is active and the learner has compared, before anything is written, so
 * assistive technology announces what arrives in it.
 */
export function LessonCritiqueResult() {
  const critique = useLessonAnswerCritique();
  if (!critique) return null;
  return (
    <div aria-live="polite">
      <LessonCritiqueCard {...critique.card} />
    </div>
  );
}
