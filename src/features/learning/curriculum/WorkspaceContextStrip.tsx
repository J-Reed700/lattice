import type { ReactNode } from 'react';

import { ChevronDown, Info, PanelRightClose, PanelRightOpen, SlidersHorizontal } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { CourseNavigator } from '@/features/learning/curriculum/CourseNavigator';
import { OutlineCitation } from '@/features/learning/curriculum/OutlineEvidence';
import type { WorkspaceTab } from '@/features/learning/curriculum/workspaceTabModel';
import { paceLine } from '@/features/learning/lessons/preparationQueue';
import { findOutlineCitation } from '@/features/learning/model/evidencePresentation';
import { CitationVisibilityToggle } from '@/features/reading/components/CitationVisibilityToggle';
import type { LearningModuleDto, LearningOutlineCitationDto, LearningOutlineEvidenceDto } from '@/lib/bindings';
import { EditModeToggle } from '@/shared/edits/EditModeToggle';

/** What the strip shows on a tab: nothing, the course controls, or those and the lesson controls. */
type StripLayout = 'none' | 'course' | 'lesson';

/** Every tab says what its strip holds, so a new tab does not compile until it does. */
const STRIP_LAYOUT: Record<WorkspaceTab, StripLayout> = {
  starting_point: 'course',
  lessons: 'lesson',
  sources: 'course',
  quizzes: 'course',
  plan: 'course',
  portability: 'none',
  workbench: 'course',
  notebook: 'course',
  recall: 'course',
  canvas: 'course',
  tutor: 'course',
};

/** The outline's citations, as the module details show them. */
export interface OutlineCitations {
  show: boolean;
  evidence: LearningOutlineEvidenceDto | null | undefined;
  onOpen: (citation: LearningOutlineCitationDto) => void;
}

/** Lesson preparation, as the strip controls it. */
export interface PreparationControls {
  /** One line on how far the course is prepared, if any lessons are still in progress. */
  courseLine: string | null;
  paceMinutes: number | null;
  /** Jobs that are running, paused, failed or need review. */
  attentionCount: number;
  /** The preparation banner has something to show but is minimized. */
  bannerMinimized: boolean;
  onManage: () => void;
  onShowBanner: () => void;
  /** Prepares every unprepared lesson of the module; absent when there are none. */
  prepareModule: { disabled: boolean; onPrepare: () => void } | null;
}

export interface WorkspaceContextStripProps {
  tab: WorkspaceTab;
  modules: LearningModuleDto[];
  module: LearningModuleDto | undefined;
  lessonId: string;
  /** A save is in flight, so the course cannot move. */
  disabled: boolean;
  onModuleChange: (module: LearningModuleDto) => void;
  onLessonChange: (lessonId: string) => void;
  citations: OutlineCitations;
  /** Absent until the course is accepted. */
  preparation: PreparationControls | null;
  /** The course journey, in its compact form; absent while the course is a draft, which shows it in full. */
  syllabus?: ReactNode;
  contextVisible: boolean;
  onToggleContext: () => void;
}

function ModuleDetails({ module, citations }: { module: LearningModuleDto; citations: OutlineCitations }) {
  return (
    <Popover>
      <PopoverTrigger
        aria-label="Module details"
        title="Module details"
        className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-text-tertiary transition-colors hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring data-[state=open]:bg-surface-raised data-[state=open]:text-text-primary"
      >
        <Info size={14} aria-hidden="true" />
      </PopoverTrigger>
      <PopoverContent align="start" collisionPadding={16} className="w-[min(24rem,calc(100vw-2rem))] text-xs">
        {module.summary && <p className="mb-2 text-xs leading-5 text-text-secondary">{module.summary}</p>}
        {citations.show && (
          <OutlineCitation citation={findOutlineCitation(citations.evidence, 'module_summary', module.id, module.summary)} onOpen={citations.onOpen} className="mb-3" />
        )}
        <h3 className="text-xs font-semibold text-text-primary">Outcomes</h3>
        <ul className="mt-2 space-y-2.5 text-xs leading-5 text-text-secondary">
          {module.outcomes.map((outcome, index) => (
            <li key={`${module.id}:${index}`}>
              <div className="flex gap-2"><span aria-hidden="true">•</span><span>{outcome}</span></div>
              {citations.show && <OutlineCitation citation={findOutlineCitation(citations.evidence, 'outcome', module.id, outcome, index)} onOpen={citations.onOpen} className="ml-4" />}
            </li>
          ))}
        </ul>
      </PopoverContent>
    </Popover>
  );
}

function CoursePreparationLine({ courseLine, paceMinutes }: Pick<PreparationControls, 'courseLine' | 'paceMinutes'>) {
  if (!courseLine) return null;
  return (
    <span className="mr-1 inline-flex flex-wrap items-center gap-1.5 text-xxs text-text-tertiary">
      <span>{courseLine}</span>
      {paceMinutes != null && <span className="text-text-muted">{paceLine(paceMinutes)}</span>}
    </span>
  );
}

function PreparationButton({ attentionCount, onManage }: Pick<PreparationControls, 'attentionCount' | 'onManage'>) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="sm"
      onClick={onManage}
      className={`h-7 gap-1.5 px-2 text-xs ${attentionCount > 0 ? 'bg-accent-muted/70 text-accent hover:bg-accent-muted' : 'text-text-secondary hover:bg-surface-raised hover:text-text-primary'}`}
    >
      <SlidersHorizontal size={12} aria-hidden="true" />
      <span>Preparation</span>
      {attentionCount > 0 && (
        <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-accent-muted px-1 text-xxs font-semibold tabular-nums text-accent">
          {attentionCount}
        </span>
      )}
    </Button>
  );
}

/** One icon button of the view options, with no box of its own until it is pointed at or on. */
const VIEW_OPTION_CLASS = 'size-7 gap-0 rounded-md border-transparent p-0 shadow-none hover:border-transparent aria-[pressed=false]:bg-transparent aria-[pressed=false]:text-text-tertiary aria-[pressed=false]:hover:bg-surface-raised aria-[pressed=false]:hover:text-text-primary';

function ViewOptions({ children }: { children: ReactNode }) {
  return (
    <div role="group" aria-label="View options" className="inline-flex shrink-0 items-center gap-0.5">
      <EditModeToggle size="sm" compact className={VIEW_OPTION_CLASS} />
      <CitationVisibilityToggle compact className={VIEW_OPTION_CLASS} />
      {children}
    </div>
  );
}

function ContextToggle({ visible, disabled, onToggle }: { visible: boolean; disabled: boolean; onToggle: () => void }) {
  return (
    <Button
      variant="ghost"
      size="sm"
      type="button"
      aria-pressed={visible}
      disabled={disabled}
      onClick={onToggle}
      className="size-7 rounded-md p-0 text-text-tertiary hover:bg-surface-raised hover:text-text-primary disabled:opacity-50 aria-pressed:bg-surface-raised aria-pressed:text-text-primary"
      title={visible ? 'Hide lesson outline and notes' : 'Show lesson outline and notes'}
    >
      {visible ? <PanelRightClose size={14} aria-hidden="true" /> : <PanelRightOpen size={14} aria-hidden="true" />}
      <span className="sr-only">Outline & notes</span>
    </Button>
  );
}

/**
 * The line under the workspace tabs: where the learner is in the course, and
 * how it is shown. Preparation joins it only while it has something to say or
 * to start; the queue itself is always behind More.
 */
export function WorkspaceContextStrip({ tab, modules, module, lessonId, disabled, onModuleChange, onLessonChange, citations, preparation, syllabus, contextVisible, onToggleContext }: WorkspaceContextStripProps) {
  const layout = STRIP_LAYOUT[tab];
  // The syllabus is the way back into the course, so every tab of an accepted course keeps it.
  if (layout === 'none') return syllabus ? <div className="studio-context-strip justify-end">{syllabus}</div> : null;
  const lessonControls = layout === 'lesson';
  const preparationHasNews = preparation !== null && (
    preparation.attentionCount > 0
    || preparation.bannerMinimized
    || (lessonControls && (preparation.courseLine !== null || preparation.prepareModule !== null))
  );
  return (
    <div className="studio-context-strip">
      <div className="studio-context-strip-left">
        {lessonControls && module && <h2 className="sr-only">{module.title}</h2>}
        <CourseNavigator
          modules={modules}
          moduleId={module?.id ?? ''}
          lessonId={lessonId}
          disabled={disabled}
          onModuleChange={onModuleChange}
          onLessonChange={onLessonChange}
        />
        {module && <ModuleDetails module={module} citations={citations} />}
      </div>

      <div className="studio-context-strip-right">
        {preparation && preparationHasNews && (
          <div className="inline-flex flex-wrap items-center gap-1" role="group" aria-label="Lesson preparation controls">
            {lessonControls && <CoursePreparationLine courseLine={preparation.courseLine} paceMinutes={preparation.paceMinutes} />}
            <PreparationButton attentionCount={preparation.attentionCount} onManage={preparation.onManage} />
            {preparation.bannerMinimized && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label="Show lesson preparation"
                title="Show preparation banner"
                onClick={preparation.onShowBanner}
                className="h-7 gap-1 px-2 text-xs text-text-secondary hover:text-text-primary"
              >
                <span>Show status</span>
                <ChevronDown size={12} aria-hidden="true" />
              </Button>
            )}
            {lessonControls && preparation.prepareModule && (
              <Button type="button" variant="outline" size="sm" disabled={preparation.prepareModule.disabled} onClick={preparation.prepareModule.onPrepare} className="h-7 px-2.5 text-xs">
                Prepare all lessons
              </Button>
            )}
          </div>
        )}
        {syllabus}
        <ViewOptions>
          {lessonControls && <ContextToggle visible={contextVisible} disabled={disabled} onToggle={onToggleContext} />}
        </ViewOptions>
      </div>
    </div>
  );
}
