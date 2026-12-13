import { useId, useRef, type ReactNode } from 'react';

import { Eye } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { checkCardName } from '@/features/learning/lessons/active/checkReveal';
import { CheckScheduling } from '@/features/learning/lessons/active/CheckScheduling';
import { useLessonAnswerText } from '@/features/learning/lessons/active/LessonAnswer';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import { MAX_LEARNER_RESPONSE_CHARS, type LearningCheckDto } from '@/lib/bindings';
import { Editable } from '@/shared/edits/Editable';

/**
 * A check (learning science lessons §3.3): the learner commits to an answer
 * to a fresh case before the reasoning is shown. Committing first, even to
 * a guess, is what makes the explanation stick; the reveal names the
 * misconception behind each plausible wrong answer. Their rating of how
 * close they came schedules the case as a review card, so it comes back
 * later from memory (§3.5). The answer, and whether the reasoning is
 * revealed, belong to the lesson answer the check is shown in; the
 * scheduling belongs to the card the check names.
 */
export function LessonCheck({ programId, lessonId, lessonTitle, section, sectionTitle, body, parts, sourceIds, active, questionView, wrapReveal }: {
  programId: string;
  lessonId: string;
  lessonTitle: string;
  /** The check's section index in its lesson. */
  section: number;
  sectionTitle?: string;
  /** The check's whole body: a rewritten check names a new card. */
  body: string;
  parts: LearningCheckDto;
  /** The section's cited source versions; the card cites them too. */
  sourceIds: string[];
  /** Whether the course is active: only an active course schedules reviews. */
  active: boolean;
  /** The case, as the lesson renders prose (with tangent selection). */
  questionView: ReactNode;
  /** Optional wrapper for the reveal prose (for example tangent selection). */
  wrapReveal?: (viewer: ReactNode) => ReactNode;
}) {
  const answerId = useId();
  const { text: answer, setText: setAnswer, compared: revealed, compare } = useLessonAnswerText();
  const revealRef = useRef<HTMLDivElement>(null);

  const reveal = () => {
    compare();
    requestAnimationFrame(() => revealRef.current?.focus());
  };

  const revealView = <MarkdownViewer content={parts.reveal} sourceLines />;

  return (
    <div className="mt-4">
      <div className="studio-lesson-prose">{questionView}</div>
      <div className="mt-5 rounded-lg border border-accent/30 bg-accent/5 p-4">
        <label htmlFor={answerId} className="block text-sm font-medium text-text-primary">Your answer</label>
        <p className="mt-1 text-xs leading-5 text-text-secondary">Commit before you look. A guess counts: answering first is what makes the explanation stick.</p>
        <textarea
          id={answerId}
          value={answer}
          onChange={(event) => setAnswer(event.target.value)}
          rows={4}
          maxLength={MAX_LEARNER_RESPONSE_CHARS}
          placeholder="What happens, and why?"
          className="mt-3 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-sm leading-6 text-text-primary outline-hidden focus:border-accent"
        />
        {!revealed && (
          <div className="mt-3 flex flex-wrap items-center gap-3">
            <Button variant="outline" type="button" disabled={!answer.trim()} onClick={reveal} className="studio-button studio-button-primary disabled:opacity-50">
              <Eye size={14} /> Check my thinking
            </Button>
            <button type="button" onClick={reveal} className="text-xs text-text-secondary underline underline-offset-2 hover:text-text-primary">
              I don’t know yet: show me
            </button>
          </div>
        )}
      </div>
      {revealed && (
        <div ref={revealRef} tabIndex={-1} className="mt-5 outline-none" aria-live="polite">
          <div className="studio-section-label">Check your thinking</div>
          <Editable
            content={{ kind: 'learning.section', key: `${lessonId}/${section}` }}
            path="/body"
            source={parts.reveal}
            sourceStart={body.length - parts.reveal.length}
            label={sectionTitle ? `answer of section ${section + 1}: ${sectionTitle}` : `answer of section ${section + 1}`}
          >
            <div className="studio-lesson-prose">
              {wrapReveal ? wrapReveal(revealView) : revealView}
            </div>
          </Editable>
          {active && (
            <CheckScheduling
              key={checkCardName(lessonId, section, body)}
              programId={programId}
              lessonId={lessonId}
              lessonTitle={lessonTitle}
              section={section}
              body={body}
              parts={parts}
              sourceIds={sourceIds}
            />
          )}
        </div>
      )}
    </div>
  );
}
