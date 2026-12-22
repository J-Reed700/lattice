import type { ReactNode } from 'react';

import { ArrowLeft } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { CoursePlanStatus } from '@/features/learning/curriculum/coursePlan/PlannedTopics';
import { OutlineReviewPanel, type OutlineOperation } from '@/features/learning/curriculum/OutlineReviewPanel';
import type { useRepairLearningOutline } from '@/features/learning/workspace/useLearningStudio';
import type { CoursePlanViewDto, LearningProgramDto } from '@/lib/bindings';

/** The most of a goal that a title can repeat before the goal is taken to be said already. */
const GOAL_ECHO_CHARS = 80;

/** What the learner can do to start a draft course. */
export interface DraftAcceptance {
  onAccept: (title: string) => void;
  pending: boolean;
  error?: string;
}

/** Lessons and quizzes done, as the header shows them. */
export interface CourseProgress {
  lessonsDone: number;
  lessonsTotal: number;
  /** Absent while the course has no quizzes. */
  quizzes: { passed: number; total: number } | null;
}

function CourseProgressLine({ progress }: { progress: CourseProgress }) {
  const { lessonsDone, lessonsTotal, quizzes } = progress;
  return (
    <div className="studio-course-progress" aria-label="Course progress">
      <span className="studio-course-progress-part">
        <span>Lessons complete</span>
        <strong>{lessonsDone}<span className="font-normal text-text-muted">/{lessonsTotal}</span></strong>
        <span className="studio-course-progress-bar" aria-hidden="true">
          <span style={{ width: `${lessonsTotal ? (lessonsDone / lessonsTotal) * 100 : 0}%` }} />
        </span>
      </span>
      {quizzes && (
        <span className="studio-course-progress-part">
          <span aria-hidden="true" className="text-border-strong">·</span>
          <span>Quizzes passed</span>
          <strong>{quizzes.passed}<span className="font-normal text-text-muted">/{quizzes.total}</span></strong>
        </span>
      )}
    </div>
  );
}

/**
 * The top of a course workspace: its title and goal, its progress, the next
 * step, and, while it is a draft, what is left to start it. The tabs of the
 * workspace go in as `children`, under it.
 */
export function WorkspaceHeader({ program, coursePlan, title, onTitleChange, outlineGeneration, repair, saving, onBack, progress, onReviewTopics, next, evidenceStatus, acceptance, syllabus, children }: {
  program: LearningProgramDto;
  /** The course plan already watched by the workspace, or null while loading. */
  coursePlan: CoursePlanViewDto | undefined;
  /** The title as edited while the course is a draft outline; the workspace keeps it while its topics are reviewed. */
  title: string;
  onTitleChange: (title: string) => void;
  outlineGeneration?: OutlineOperation;
  repair: ReturnType<typeof useRepairLearningOutline>;
  /** A save is in flight, so the learner cannot leave. */
  saving: boolean;
  onBack: () => void;
  progress: CourseProgress;
  /** Absent until the course has planned topics to review. */
  onReviewTopics: (() => void) | null;
  /** The step the learner takes next: the course coach, or the way to continue a draft. */
  next: ReactNode;
  evidenceStatus: ReactNode;
  acceptance: DraftAcceptance;
  /** The journey a draft course shows under its header. */
  syllabus: ReactNode;
  children: ReactNode;
}) {
  const draft = program.summary.status === 'draft';
  const outlineBlocked = repair.isPending || outlineGeneration?.isPending || Boolean(program.outlineReview && program.outlineReview.status !== 'passed');
  // The goal once, behind a disclosure, and never when it is the title (§2.2).
  const goal = program.summary.goal.trim();
  const shownTitle = (draft ? title : program.summary.title).trim();
  const showGoal = Boolean(goal) && goal !== shownTitle && !shownTitle.startsWith(goal.slice(0, GOAL_ECHO_CHARS));
  return (
    <div className="studio-ws-header">
      {/* Row 1: the course and its goal, then how far the learner is and the next step. */}
      <header className="studio-header-row-1">
        <div className="studio-header-identity">
          <button
            type="button"
            disabled={saving}
            onClick={onBack}
            className="studio-course-back disabled:opacity-50"
          >
            <ArrowLeft size={14} aria-hidden="true" />
            <span>{saving ? 'Saving your work…' : 'All programs'}</span>
          </button>
          <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle" />
          {draft ? (
            <>
              <span className="shrink-0 rounded-md bg-accent-muted px-2 py-0.5 text-xxs font-semibold text-accent">Draft outline</span>
              <h1 className="sr-only">{title || 'Untitled program'}</h1>
              <label className="sr-only" htmlFor="program-title">Program title</label>
              <input id="program-title" aria-label="Program title" value={title} onChange={(e) => onTitleChange(e.target.value)} className="studio-course-title-input" />
            </>
          ) : (
            <h1 className="studio-course-title font-sans font-semibold tracking-[-0.025em]" title={program.summary.title}>{program.summary.title}</h1>
          )}
          {showGoal && (
            <Popover>
              <PopoverTrigger className="studio-course-goal-trigger">Goal</PopoverTrigger>
              <PopoverContent align="start" collisionPadding={16} className="studio-course-goal-card">
                <p className="whitespace-pre-line">{goal}</p>
              </PopoverContent>
            </Popover>
          )}
        </div>

        <div className="studio-header-actions">
          <div className="studio-header-meta">
            <CourseProgressLine progress={progress} />
            {onReviewTopics && (
              <Button type="button" variant="ghost" size="sm" disabled={saving} onClick={onReviewTopics} className="h-7 px-2 text-xs text-text-secondary hover:bg-surface-raised hover:text-text-primary">
                Review topics
              </Button>
            )}
          </div>
          {next}
        </div>
      </header>

      {evidenceStatus}
      {draft && (
        <div className="studio-course-draft-actions">
          <p>{outlineBlocked ? 'Resolve the outline findings before starting this course.' : 'Starting prepares module 1 now, and each next module while you study.'}</p>
          <div className="flex items-center gap-3">
            {acceptance.error && <span role="alert" className="max-w-xs text-xs text-danger-fg">{acceptance.error}</span>}
            <Button type="button" disabled={acceptance.pending || outlineBlocked || !title.trim()} onClick={() => acceptance.onAccept(title.trim())}>
              {acceptance.pending ? 'Starting…' : 'Start this course'}
            </Button>
          </div>
        </div>
      )}
      <OutlineReviewPanel program={program} generation={outlineGeneration} repair={repair} />
      {!program.sources.length && draft && <p className="mt-2 text-xs leading-5 text-text-muted">Topic-based course · AI-authored from general knowledge. Add references in Sources to ground future lessons.</p>}
      {draft && <CoursePlanStatus programId={program.summary.id} plan={coursePlan} className="mt-2" />}
      {syllabus}

      {children}
    </div>
  );
}
