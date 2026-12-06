import { createContext, useContext, useMemo, type ReactNode } from 'react';

import { useLessonCritique, type AnswerCritique, type CritiqueLabels } from '@/features/learning/lessons/active/useLessonCritique';
import { useLessonDraft, useLessonFlag } from '@/features/learning/lessons/active/useLessonDraft';
import type { LessonResponseDto } from '@/lib/bindings';

const CHECK_CRITIQUE_LABELS: CritiqueLabels = {
  idle: 'Check my reasoning with AI',
  pending: 'Checking reasoning…',
  again: 'Re-check my reasoning with AI',
  checking: 'Checking your reasoning against the lesson…',
};

const RECALL_CRITIQUE_LABELS: CritiqueLabels = {
  idle: 'Check my recall with AI',
  pending: 'Checking recall…',
  again: 'Re-check my recall with AI',
  checking: 'Checking your recall against the lesson…',
};

/**
 * The controlled answer state for one part of a lesson: what the learner has
 * written and whether they have compared it. Held in its own context so typing
 * does not re-render consumers that only read the model's critique.
 */
export interface LessonAnswerText {
  /** What the learner has written, kept on this device. */
  text: string;
  setText: (next: string) => void;
  /** Whether the learner has asked to see what to compare their answer with: a check's reasoning, the lesson's takeaways. */
  compared: boolean;
  compare: () => void;
}

const LessonAnswerTextContext = createContext<LessonAnswerText | null>(null);
const LessonAnswerCritiqueContext = createContext<AnswerCritique | null | undefined>(undefined);

/** The text and compare state of the section's answer, without subscribing to critique updates. */
export function useLessonAnswerText(): LessonAnswerText {
  const answer = useContext(LessonAnswerTextContext);
  if (!answer) throw new Error('useLessonAnswerText must be used within a lesson answer scope.');
  return answer;
}

/** The model's critique of the section's answer, without subscribing to per-character text edits. */
export function useLessonAnswerCritique(): AnswerCritique | null {
  const critique = useContext(LessonAnswerCritiqueContext);
  if (critique === undefined) throw new Error('useLessonAnswerCritique must be used within a lesson answer scope.');
  return critique;
}

interface AnswerScopeProps {
  programId: string;
  lessonId: string;
  /** Whether the course is active: only then can the model critique the answer. */
  active: boolean;
  /** What the learner has written, with the part of the lesson it answers. */
  response: LessonResponseDto;
  setText: (next: string) => void;
  labels: CritiqueLabels;
  compared: boolean;
  compare: () => void;
  children: ReactNode;
}

/** Gives its subtree one answer, with the critique that goes with it. */
function AnswerScope({ programId, lessonId, active, response, setText, labels, compared, compare, children }: AnswerScopeProps) {
  const critique = useLessonCritique({ programId, lessonId, response, labels });
  const text = response.learnerResponse;
  const answerText = useMemo<LessonAnswerText>(
    () => ({ text, setText, compared, compare }),
    [text, setText, compared, compare],
  );
  const activeCritique = active && compared ? critique : null;
  return (
    <LessonAnswerTextContext.Provider value={answerText}>
      <LessonAnswerCritiqueContext.Provider value={activeCritique}>
        {children}
      </LessonAnswerCritiqueContext.Provider>
    </LessonAnswerTextContext.Provider>
  );
}

/** The answer to the check at one section: the learner has compared once they have revealed its reasoning. */
export function CheckAnswerScope({ programId, lessonId, section, active, children }: {
  programId: string;
  lessonId: string;
  /** The check's section index in its lesson. */
  section: number;
  active: boolean;
  children: ReactNode;
}) {
  const draftKey = `${lessonId}.check.${section}`;
  const [text, setText] = useLessonDraft(draftKey);
  const [revealed, reveal] = useLessonFlag(`${draftKey}.revealed`);
  const response = useMemo<LessonResponseDto>(() => ({ kind: 'check', sectionIndex: section, learnerResponse: text }), [section, text]);
  return (
    <AnswerScope
      programId={programId}
      lessonId={lessonId}
      active={active}
      response={response}
      setText={setText}
      labels={CHECK_CRITIQUE_LABELS}
      compared={revealed}
      compare={reveal}
    >
      {children}
    </AnswerScope>
  );
}

/** The learner's explanation of a lesson from memory: the lesson owns whether they have compared it with the takeaways. */
export function RecallAnswerScope({ programId, lessonId, active, compared, onCompare, children }: {
  programId: string;
  lessonId: string;
  active: boolean;
  compared: boolean;
  onCompare: () => void;
  children: ReactNode;
}) {
  const [text, setText] = useLessonDraft(`${lessonId}.from-memory`);
  const response = useMemo<LessonResponseDto>(() => ({ kind: 'from_memory', learnerResponse: text }), [text]);
  return (
    <AnswerScope
      programId={programId}
      lessonId={lessonId}
      active={active}
      response={response}
      setText={setText}
      labels={RECALL_CRITIQUE_LABELS}
      compared={compared}
      compare={onCompare}
    >
      {children}
    </AnswerScope>
  );
}
