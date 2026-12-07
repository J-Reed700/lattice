import type { ReactNode } from 'react';

import { CoursePlanStatus } from '@/features/learning/curriculum/coursePlan/PlannedTopics';
import { ModuleMilestones } from '@/features/learning/curriculum/ModuleMilestones';
import { LessonCard } from '@/features/learning/lessons/LessonCard';
import { NotebookPanel } from '@/features/learning/memory/MemoryPanels';
import type { NotebookDrafts } from '@/features/learning/memory/notebookDrafts';
import type { useLearningMemory } from '@/features/learning/memory/useLearningMemory';
import { LessonQuizCallout } from '@/features/learning/quizzes/LessonQuizCallout';
import type { CoursePlanViewDto, LearningLessonDto, LearningModuleDto, LearningOutlineCitationDto, LearningOutlineEvidenceDto, LearningProgramDto } from '@/lib/bindings';

/** What the learner can do from the lessons of a module. */
export interface LessonsTabActions {
  /** Starts preparing a lesson. */
  onPrepare: (lesson: LearningLessonDto) => void;
  onComplete: (lesson: LearningLessonDto) => void;
  /** Selects a lesson once the pending saves are done; false if it was not selected. */
  onSelect: (lessonId: string) => Promise<boolean>;
  onPractice: (lessonId: string) => void;
  onReview?: (programId: string, lessonId: string, claimId?: string) => void;
  onOpenSources: () => void;
  onOpenNotebook: () => void;
  onOpenQuiz: (formId: string) => void;
  onApply: () => void;
  onShowModuleTest: (moduleId: string) => void;
  onBuildProject: (module: LearningModuleDto) => void;
}

/** The lessons of the module the learner is in, and the milestones that follow them. */
export function LessonsTab({ program, coursePlan, module, selectedLessonId, resumeLessonId, outlineEvidence, onOpenOutlineCitation, renderTopics, contextVisible, memory, notebookDrafts, preparePending, completePending, actions }: {
  program: LearningProgramDto;
  /** The course plan already watched by the workspace, or null while loading. */
  coursePlan: CoursePlanViewDto | undefined;
  module: LearningModuleDto | undefined;
  selectedLessonId: string;
  /** The lesson the course resumes at, which is current while the course has no current lesson of its own. */
  resumeLessonId: string | undefined;
  outlineEvidence: LearningOutlineEvidenceDto | null | undefined;
  onOpenOutlineCitation: (citation: LearningOutlineCitationDto) => void;
  /** The topics planned for a lesson, as the course page shows them. */
  renderTopics: (lessonId: string) => ReactNode;
  contextVisible: boolean;
  memory: ReturnType<typeof useLearningMemory>;
  notebookDrafts: NotebookDrafts;
  preparePending: boolean;
  completePending: boolean;
  actions: LessonsTabActions;
}) {
  const active = program.summary.status === 'active';
  const hasUnpreparedLessons = program.modules.some((candidate) => candidate.lessons.some((lesson) => lesson.preparation === 'outline' && !lesson.completed));
  return (
    <>
      <div className="studio-lessons">
        {active && hasUnpreparedLessons && <CoursePlanStatus programId={program.summary.id} plan={coursePlan} />}
        {!module?.lessons.length
          ? <p className="rounded-lg bg-surface p-6 text-sm text-text-muted">This module has no lessons in its outline.</p>
          : module.lessons.map((lesson, index) => (
            <LessonCard
              key={lesson.id}
              lesson={lesson}
              number={`${program.modules.indexOf(module) + 1}.${index + 1}`}
              moduleId={module.id}
              outlineEvidence={outlineEvidence}
              onOpenOutlineCitation={onOpenOutlineCitation}
              program={program}
              selected={lesson.id === selectedLessonId}
              isCurrent={lesson.id === program.summary.currentLessonId || (lesson.id === resumeLessonId && !program.summary.currentLessonId)}
              pending={completePending || (lesson.preparation === 'outline' && preparePending)}
              onPrepare={() => actions.onPrepare(lesson)}
              onComplete={() => actions.onComplete(lesson)}
              onSelect={() => actions.onSelect(lesson.id)}
              onPractice={() => actions.onPractice(lesson.id)}
              onReview={actions.onReview}
              contextVisible={contextVisible}
              onSources={actions.onOpenSources}
              topics={active ? renderTopics(lesson.id) : undefined}
              notebook={active && lesson.id === selectedLessonId
                ? <NotebookPanel compact enabled program={program} lessonId={lesson.id} memory={memory.data} memoryLoading={memory.isLoading} memoryError={memory.error?.message} onRetryMemory={() => void memory.refetch()} drafts={notebookDrafts} onOpenNotebook={actions.onOpenNotebook} />
                : undefined}
              quizCallout={active && lesson.preparation === 'ready' ? <LessonQuizCallout program={program} lesson={lesson} onOpenForm={actions.onOpenQuiz} onViewResult={actions.onOpenQuiz} /> : null}
            />
          ))}
      </div>
      {active && (
        <ModuleMilestones
          program={program}
          module={module}
          onApply={actions.onApply}
          onOpenQuiz={actions.onOpenQuiz}
          onShowModuleTest={actions.onShowModuleTest}
          onBuildProject={actions.onBuildProject}
        />
      )}
    </>
  );
}
