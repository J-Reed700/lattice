/**
 * Recall tab workspace switching between In-Studio FSRS review, Brain dump free recall,
 * and versioned card schedules.
 */

import type { ComponentProps } from 'react';

import { RecallPanel } from '@/features/learning/memory/MemoryPanels';
import { useSaveLearningCardDraft } from '@/features/learning/memory/useLearningMemory';
import { ActiveRecallBrainDump } from '@/features/learning/recall/ActiveRecallBrainDump';
import { RecallEvolutionPanel } from '@/features/learning/recall/RecallEvolutionPanel';
import type { LearningLessonDto, LearningProgramDto } from '@/lib/bindings';

export type ProgramRecallView = 'lesson' | 'evolution' | 'brain-dump';

type RecallPanelProps = ComponentProps<typeof RecallPanel>;

interface ProgramRecallTabProps {
  program: LearningProgramDto;
  currentLesson?: LearningLessonDto;
  recallView: ProgramRecallView;
  onRecallViewChange: (view: ProgramRecallView) => void;
  memory: RecallPanelProps['memory'];
  memoryLoading: boolean;
  memoryError?: string;
  onRetryMemory: () => void;
}

export function ProgramRecallTab({
  program,
  currentLesson,
  recallView,
  onRecallViewChange,
  memory,
  memoryLoading,
  memoryError,
  onRetryMemory,
}: ProgramRecallTabProps) {
  const saveRecallDraft = useSaveLearningCardDraft();

  return (
    <div className="mt-4 space-y-4">
      <div role="group" aria-label="Recall view" className="inline-flex w-fit flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-1 text-xs">
        <button
          type="button"
          aria-pressed={recallView === 'lesson'}
          onClick={() => onRecallViewChange('lesson')}
          className={`inline-flex h-7 items-center rounded-md px-3 text-xs font-medium transition-colors ${
            recallView === 'lesson' ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-secondary hover:text-text-primary'
          }`}
        >
          In-Studio review
        </button>
        <button
          type="button"
          aria-pressed={recallView === 'brain-dump'}
          onClick={() => onRecallViewChange('brain-dump')}
          className={`inline-flex h-7 items-center rounded-md px-3 text-xs font-medium transition-colors ${
            recallView === 'brain-dump' ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-secondary hover:text-text-primary'
          }`}
        >
          Free recall (Brain dump)
        </button>
        <button
          type="button"
          aria-pressed={recallView === 'evolution'}
          onClick={() => onRecallViewChange('evolution')}
          className={`inline-flex h-7 items-center rounded-md px-3 text-xs font-medium transition-colors ${
            recallView === 'evolution' ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-secondary hover:text-text-primary'
          }`}
        >
          Versioned cards & schedules
        </button>
      </div>

      {recallView === 'lesson' && (
        <RecallPanel
          program={program}
          lessonId={currentLesson?.id}
          memory={memory}
          memoryLoading={memoryLoading}
          memoryError={memoryError}
          onRetryMemory={onRetryMemory}
        />
      )}

      {recallView === 'brain-dump' && (
        <ActiveRecallBrainDump
          program={program}
          lesson={currentLesson}
          onDraftMissedConcept={async (question, answer) => {
            if (!currentLesson?.id) throw new Error('Select a lesson before turning a concept into a recall card.');
            await saveRecallDraft.mutateAsync({
              draftId: null,
              programId: program.summary.id,
              lessonId: currentLesson.id,
              question,
              answer,
              explanation: 'Drafted from free recall gap analysis',
              sourceIds: [],
            });
          }}
        />
      )}

      {recallView === 'evolution' && (
        <RecallEvolutionPanel programId={program.summary.id} active />
      )}
    </div>
  );
}
