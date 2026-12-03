import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, ArrowRight, ChevronDown, PanelRightClose, PanelRightOpen, SlidersHorizontal, X } from 'lucide-react';

import { PlainError } from '@/components/PlainError';
import { Button } from '@/components/ui/button';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { useLearningOutlineEvidence } from '@/features/learning/api/evidenceQueries';
import { learningQuizOverviewKey } from '@/features/learning/api/learningQueryKeys';
import { CourseCoach } from '@/features/learning/curriculum/CourseCoach';
import { CourseNavigator } from '@/features/learning/curriculum/CourseNavigator';
import { CoursePlanStatus, LessonTopics } from '@/features/learning/curriculum/coursePlan/PlannedTopics';
import { TopicsReviewScreen } from '@/features/learning/curriculum/coursePlan/TopicsReviewScreen';
import { useCoursePlan } from '@/features/learning/curriculum/coursePlan/useCoursePlan';
import { type CourseStep } from '@/features/learning/curriculum/courseProgress';
import { CourseSyllabus } from '@/features/learning/curriculum/CourseSyllabus';
import { OutlineCitation, OutlineEvidenceStatus } from '@/features/learning/curriculum/OutlineEvidence';
import { OutlineReviewPanel, type OutlineOperation } from '@/features/learning/curriculum/OutlineReviewPanel';
import { PlanPanel } from '@/features/learning/curriculum/PlanPanel';
import { ProgramRecallTab, type ProgramRecallView } from '@/features/learning/curriculum/ProgramRecallTab';
import { StartingPointPanel } from '@/features/learning/curriculum/StartingPointPanel';
import { useLearningPlan } from '@/features/learning/curriculum/useLearningPlan';
import { StudyHabitsBar, type FrameworkAction } from '@/features/learning/habits';
import { LessonCard } from '@/features/learning/lessons/LessonCard';
import { LessonPreparationControlCenter } from '@/features/learning/lessons/LessonPreparationControlCenter';
import { LessonPreparationLine } from '@/features/learning/lessons/LessonPreparationLine';
import { LessonPreparationStatus } from '@/features/learning/lessons/LessonPreparationProgress';
import { paceLine } from '@/features/learning/lessons/preparationQueue';
import { currentPreparationJobs, heldLessonIds } from '@/features/learning/lessons/review/claimReviewPresentation';
import { usePreparationBannerState } from '@/features/learning/lessons/usePreparationBannerState';
import { NotebookPanel } from '@/features/learning/memory/MemoryPanels';
import { useLearningMemory } from '@/features/learning/memory/useLearningMemory';
import { findOutlineCitation } from '@/features/learning/model/evidencePresentation';
import { PortabilityPanel } from '@/features/learning/portability/PortabilityPanel';
import { usePortabilityRunStore } from '@/features/learning/portability/portabilityRunStore';
import { PracticeArea } from '@/features/learning/practice/home/PracticeArea';
import { usePracticeView } from '@/features/learning/practice/home/usePracticeView';
import { LessonQuizCallout } from '@/features/learning/quizzes/LessonQuizCallout';
import { ModuleTestCallout } from '@/features/learning/quizzes/ModuleTestCallout';
import { QuizzesOverview } from '@/features/learning/quizzes/QuizzesOverview';
import { useQuizOverview } from '@/features/learning/quizzes/useQuizzes';
import { CourseIndexNotice } from '@/features/learning/sources/CourseIndexNotice';
import { SourceLine } from '@/features/learning/sources/SourceLine';
import { SourceMaintenancePanel } from '@/features/learning/sources/SourceMaintenancePanel';
import { SourcesPanel } from '@/features/learning/sources/SourcesPanel';
import { useCourseIndexOpen, useEvidenceWaitsForIndex } from '@/features/learning/sources/useCourseIndexStatus';
import { useSavedSourceReader } from '@/features/learning/sources/useSavedSourceReader';
import { ProgramTangents, ProgramTangentsTrigger } from '@/features/learning/tangents/ProgramTangents';
import { TutorPanel } from '@/features/learning/tutor/TutorPanel';
import { useRepairLearningOutline } from '@/features/learning/workspace/useLearningStudio';
import { CitationVisibilityToggle } from '@/features/reading/components/CitationVisibilityToggle';
import { useReaderClosesWithOwner } from '@/features/reading/hooks/useReaderClosesWithOwner';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { useEffectiveTheme } from '@/hooks/useApplyTheme';
import type { LearningLessonDto, LearningModuleDto, LearningOutlineCitationDto, LearningProgramDto } from '@/lib/bindings';
import { flushPendingSaves } from '@/lib/pendingSaves';
import type { StudyDestination, StudyTab } from '@/lib/studyActivity';
import { EditModeToggle } from '@/shared/edits/EditModeToggle';


const LazyCanvasPanel = lazy(() => import('@/features/learning/canvas/CanvasPanel'));

type Tab = StudyTab;
type NotebookDraft = { title: string; content: string };

export function ProgramWorkspace({ program, destination, outlineGeneration, initialTangentId, onBack, onOpenProgram, onAccept, acceptPending, acceptError, onPrepare, onPrepareModule, onLessonOpened, preparePending, prepareError, onComplete, completePending, completeError, onReview, onReaderContextChange }: {
  destination?: StudyDestination;
  outlineGeneration?: OutlineOperation;
  initialTangentId?: string | null;
  program: LearningProgramDto; onBack: () => void; onAccept: (title: string) => void; acceptPending: boolean; acceptError?: string;
  /** Opens another course, e.g. the copy an import just created. */
  onOpenProgram: (programId: string) => void;
  onPrepare: (lesson: LearningLessonDto) => void; preparePending: boolean; prepareError?: Error;
  onPrepareModule?: (module: LearningModuleDto) => void;
  /** Called when the learner opens a prepared lesson, so the course can prepare ahead of it. */
  onLessonOpened?: (lessonId: string) => void;
  onComplete: (lesson: LearningLessonDto) => void; completePending: boolean; completeError?: Error;
  /** Opens a lesson's claim review screen (UI design §2.3). */
  onReview?: (programId: string, lessonId: string, claimId?: string) => void;
  /** Reports active tab / Tutor chat changes so ReaderPane can reset on switch. */
  onReaderContextChange?: (context: string) => void;
}) {
  const [moduleId, setModuleId] = useState(() => program.modules.find((m) => m.lessons.some((l) => l.id === program.summary.currentLessonId))?.id ?? program.modules[0]?.id ?? '');
  const [lessonId, setLessonId] = useState(program.summary.currentLessonId ?? program.modules[0]?.lessons[0]?.id ?? '');
  const [tab, setTab] = useState<Tab>('lessons');
  const [tutorChatId, setTutorChatId] = useState<string | null>(null);
  useEffect(() => {
    onReaderContextChange?.(`${tab}:${tab === 'tutor' ? (tutorChatId ?? '') : ''}`);
  }, [onReaderContextChange, tab, tutorChatId]);
  const [preparationExpanded, setPreparationExpanded] = useState(false);
  const [dismissedInlineError, setDismissedInlineError] = useState<Error | null>(null);
  const [controlCenterOpen, setControlCenterOpen] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [reviewingTopics, setReviewingTopics] = useState(false);
  const [contextVisible, setContextVisible] = useState(true);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const moreMenuRef = useRef<HTMLDivElement>(null);
  const [canvasOpened, setCanvasOpened] = useState(false);
  const practiceView = usePracticeView({ kind: 'home' });
  // The quiz open in the Quizzes tab (runner or result), and a module test row to bring into view.
  const [quizFormId, setQuizFormId] = useState<string | null>(null);
  const [quizModuleFocus, setQuizModuleFocus] = useState<string | null>(null);
  const [recallView, setRecallView] = useState<ProgramRecallView>('lesson');
  const [sourcesView, setSourcesView] = useState<'library' | 'maintenance'>('library');
  const handleImported = useCallback((importedProgramId: string) => {
    // A copy or another course: land on it, which resumes at its current lesson.
    if (importedProgramId !== program.summary.id) { onOpenProgram(importedProgramId); return; }
    // Import flushes pending saves first. Retained workbenches must now discard
    // local session selections and saved lab snapshots, even when IDs/revisions
    // match the replaced course. The import panel itself stays open.
    practiceView.reset();
    setCanvasOpened(false);
    setQuizFormId(null);
    setNotebookDrafts({});
  }, [onOpenProgram, practiceView, program.summary.id]);
  const importSeq = usePortabilityRunStore((state) => state.importFlow.importSeq);
  const lastImported = usePortabilityRunStore((state) => state.importFlow.lastImported);
  const handledImportSeqRef = useRef(importSeq);
  useEffect(() => {
    if (importSeq <= handledImportSeqRef.current || !lastImported) return;
    handledImportSeqRef.current = importSeq;
    // If ImportCourseFlow was mounted inside PortabilityPanel, its own callback handles
    // navigation; when unmounted (user switched tabs or left /studio), handle it here.
    if (usePortabilityRunStore.getState().importFlow.mountedCount === 0) {
      handleImported(lastImported.programId);
    }
  }, [handleImported, importSeq, lastImported]);
  const openedDestination = useRef<StudyDestination | undefined>(undefined);
  useEffect(() => {
    if (!destination?.tab || openedDestination.current === destination) return;
    openedDestination.current = destination;
    const next = destination.tab;
    const targetModule = program.modules.find(module => destination.lessonId ? module.lessons.some(lesson => lesson.id === destination.lessonId) : module.id === destination.moduleId);
    if (targetModule) {
      setModuleId(targetModule.id);
      setLessonId(destination.lessonId ?? targetModule.lessons[0]?.id ?? '');
    }
    if (destination.formId) setQuizFormId(destination.formId);
    if (next === 'quizzes' && !destination.formId) setQuizModuleFocus(destination.lessonId ? null : destination.moduleId ?? null);
    const resolvedTab = next === 'study' ? 'lessons' : next === 'practical' || next === 'drills' ? 'workbench' : next;
    setTab(resolvedTab);
    setMoreOpen(false);
    if (resolvedTab === 'canvas') setCanvasOpened(true);
    if (next === 'practical') practiceView.openActivity();
    if (next === 'drills') practiceView.openDrill();
  }, [destination, program.modules, practiceView]);
  const [title, setTitle] = useState(program.summary.title);
  const [notebookDrafts, setNotebookDrafts] = useState<Record<string, NotebookDraft>>({});
  // A tutor turn may add to a lesson's note; a draft kept from before would save over it.
  const clearNotebookDrafts = useCallback(() => setNotebookDrafts({}), []);
  const [savingBeforeMove, setSavingBeforeMove] = useState(false);
  const repair = useRepairLearningOutline(program.summary.id);
  const outlineBlocked = repair.isPending || outlineGeneration?.isPending || Boolean(program.outlineReview && program.outlineReview.status !== 'passed');
  const activeProgram = program.summary.status === 'active';
  const coursePlan = useCoursePlan(program.summary.id).data;
  const topicsPlanned = coursePlan?.state === 'planned';
  const topicsOf = (lessonId: string) => (coursePlan?.state === 'planned' ? coursePlan.entries.find((candidate) => candidate.topics.lessonId === lessonId) : undefined);
  const hasUnpreparedLessons = program.modules.some((module) => module.lessons.some((lesson) => lesson.preparation === 'outline' && !lesson.completed));
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const outlineReader = useSavedSourceReader(program.summary.id);
  const outlineOwner = `outline:${program.summary.id}`;
  useReaderClosesWithOwner(outlineOwner);
  const openOutlineCitation = useCallback(
    (citation: LearningOutlineCitationDto) => {
      void outlineReader.open(outlineOwner, [
        {
          versionId: citation.sourceId,
          quote: citation.quote,
          number: citation.number,
          support: citation.support,
        },
      ]);
    },
    [outlineOwner, outlineReader],
  );
  const outlineEvidence = useLearningOutlineEvidence(
    program.summary.id,
    program.summary.revision,
    showCitations && program.sources.length > 0,
  );
  const visibleOutlineEvidence = showCitations && !outlineEvidence.isError ? outlineEvidence.data : null;
  const allLessons = program.modules.flatMap((m) => m.lessons.map((lesson) => ({ module: m, lesson })));
  const preparationPlan = useLearningPlan(activeProgram ? program.summary.id : '', preparePending);
  const planJobs = useMemo(() => preparationPlan.data?.jobs ?? [], [preparationPlan.data?.jobs]);
  const {
    preparationModel,
    preparationJob,
    queuedMore,
    failedPreparationJobs,
    hasPreparationBanner,
    preparationMinimized,
    setPreparationMinimized,
    dismissedJobIds,
    dismissPreparationJobs,
    preparationAttentionCount,
    courseLine,
    paceMinutes,
  } = usePreparationBannerState(program, planJobs, preparePending, activeProgram);
  const activeInlineError = prepareError ?? completeError;
  // A course step that would prepare a lesson only opens it while the course's references index.
  // While the workspace is open, the course's index embeds first.
  useCourseIndexOpen(program.summary.id);
  const waitsForIndex = useEvidenceWaitsForIndex(program.summary.id);
  const memoryQuery = useLearningMemory(program.summary.id, activeProgram);
  const theme = useEffectiveTheme();
  const currentModule = program.modules.find((m) => m.id === moduleId) ?? program.modules[0];
  const currentModuleGroup = preparationModel.modules.find((group) => group.module.id === currentModule?.id);
  const unqueuedInModule = (currentModuleGroup?.rows ?? [])
    .filter((row) => !row.lesson.completed && (row.status === 'not_started' || row.status === 'paused' || row.status === 'failed'))
    .map((row) => row.lesson);
  const currentLesson = lessonId ? (currentModule?.lessons.find((l) => l.id === lessonId) ?? currentModule?.lessons[0]) : undefined;
  const lessonOpened = useRef(onLessonOpened);
  lessonOpened.current = onLessonOpened;
  const openedLessonId = currentLesson?.id;
  const openedPreparation = currentLesson?.preparation;
  useEffect(() => {
    if (activeProgram && openedLessonId && openedPreparation === 'ready') lessonOpened.current?.(openedLessonId);
  }, [activeProgram, program.summary.id, openedLessonId, openedPreparation]);
  const completedCount = allLessons.filter(({ lesson }) => lesson.completed).length;
  const readyCount = allLessons.filter(({ lesson }) => lesson.preparation === 'ready').length;
  const quizzes = useQuizOverview(program.summary.id, activeProgram);
  const testsPassed = quizzes.data?.modules.filter((module) => module.test.verdict === 'passed').length ?? 0;
  const queryClient = useQueryClient();
  // A prepared or replaced lesson changes what its quiz can ask.
  useEffect(() => { void queryClient.invalidateQueries({ queryKey: learningQuizOverviewKey(program.summary.id) }); }, [queryClient, program.summary.id, program.summary.revision]);
  const resume = allLessons.find(({ lesson }) => lesson.id === program.summary.currentLessonId) ?? allLessons.find(({ lesson }) => !lesson.completed);
  const primary = [{ id: 'lessons' as const, label: 'Lessons' }, { id: 'workbench' as const, label: 'Practice' }, { id: 'quizzes' as const, label: 'Quizzes' }, { id: 'recall' as const, label: 'Recall' }, { id: 'notebook' as const, label: 'Notebook' }, { id: 'tutor' as const, label: 'Tutor' }, { id: 'sources' as const, label: 'Sources' }];
  const activateTab = (next: Tab) => {
    if (next === 'canvas') setCanvasOpened(true);
    if (next === 'practical') practiceView.openActivity();
    if (next === 'drills') practiceView.openDrill();
    setMoreOpen(false);
    setTab(next === 'practical' || next === 'drills' ? 'workbench' : next);
  };
  const selectTab = (next: Tab) => {
    void afterNotebookSave(() => activateTab(next));
  };
  const selectMoreTab = (next: Tab) => {
    void afterNotebookSave(() => {
      activateTab(next);
      requestAnimationFrame(() => document.getElementById('workspace-panel')?.focus());
    });
  };
  const handleSelectFramework = (action: FrameworkAction) => {
    switch (action) {
      case 'recall-dump':
        setRecallView('brain-dump');
        selectTab('recall');
        break;
      case 'spaced-repetition':
        setRecallView('evolution');
        selectTab('recall');
        break;
      case 'feynman':
        practiceView.openAttempt('feynman');
        selectTab('workbench');
        break;
      case 'interleaving':
        setRecallView('lesson');
        selectTab('recall');
        break;
      case 'dual-coding':
        selectMoreTab('canvas');
        break;
      case 'handwritten-notes':
        selectTab('notebook');
        break;
    }
  };
  const practiceTab = tab === 'workbench';
  useEffect(() => {
    if (!moreOpen) return;
    const first = moreMenuRef.current?.querySelector<HTMLElement>('[role="menuitem"]');
    first?.focus();
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setMoreOpen(false);
        moreButtonRef.current?.focus();
      }
    };
    document.addEventListener('keydown', closeOnEscape);
    return () => document.removeEventListener('keydown', closeOnEscape);
  }, [moreOpen]);

  const goToStep = (step: CourseStep) => {
    void afterNotebookSave(() => {
      const target = allLessons.find(({ lesson }) => lesson.id === step.lessonId);
      if (target) { setModuleId(target.module.id); setLessonId(target.lesson.id); }
      if (step.kind === 'starting_point') activateTab('starting_point');
      else if (step.kind === 'assessment') { setQuizFormId(step.formId ?? null); activateTab('quizzes'); }
      else if (step.kind === 'quiz' && target) { activateTab('lessons'); requestAnimationFrame(() => focusQuizCallout(target.lesson.id)); }
      else if (step.kind === 'assignment') activateTab('workbench');
      else if (step.kind === 'recall') activateTab('recall');
      else {
        activateTab('lessons');
        const targetRow = target ? preparationModel.rows.find((row) => row.lesson.id === target.lesson.id) : undefined;
        const targetActive = targetRow?.status === 'running' || targetRow?.status === 'queued';
        if (target?.lesson.preparation === 'outline' && !preparePending && !targetActive && !waitsForIndex) onPrepare(target.lesson);
        if (step.kind === 'guided' && target) requestAnimationFrame(() => document.getElementById(`guided-${target.lesson.id}`)?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
      }
    });
  };

  const focusQuizCallout = (lessonId: string) => {
    const callout = document.getElementById(`quiz-callout-${lessonId}`);
    callout?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    callout?.focus({ preventScroll: true });
  };
  const openQuiz = (formId: string) => void afterNotebookSave(() => { setQuizFormId(formId); activateTab('quizzes'); });
  const showModuleTest = (moduleId: string) => void afterNotebookSave(() => { setQuizFormId(null); setQuizModuleFocus(moduleId); activateTab('quizzes'); });
  const afterNotebookSave = async (move: () => void) => {
    if (savingBeforeMove) return false;
    setSavingBeforeMove(true);
    const saved = await flushPendingSaves();
    setSavingBeforeMove(false);
    if (!saved) return false;
    move();
    return true;
  };
  const openModule = (module: LearningModuleDto) => void afterNotebookSave(() => {
    setModuleId(module.id);
    setLessonId(module.lessons.find((lesson) => !lesson.completed)?.id ?? module.lessons[0]?.id ?? '');
    setTab('lessons');
  });
  const openLesson = (module: LearningModuleDto, selectedLessonId: string) => void afterNotebookSave(() => {
    setModuleId(module.id);
    setLessonId(selectedLessonId);
    setTab('lessons');
    requestAnimationFrame(() => document.getElementById(`lesson-${selectedLessonId}`)?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
  });

  const effectiveTangentId = initialTangentId ?? destination?.tangentId ?? null;
  // The goal once, behind a disclosure, and never when it is the title (§2.2).
  const goal = program.summary.goal.trim();
  const shownTitle = (program.summary.status === 'draft' ? title : program.summary.title).trim();
  const showGoal = Boolean(goal) && goal !== shownTitle && !shownTitle.startsWith(goal.slice(0, 80));
  const lessonTitles = Object.fromEntries(allLessons.map(({ lesson }) => [lesson.id, lesson.title]));
  const openReview = onReview ? (programId: string, reviewLessonId: string, claimId?: string) => void afterNotebookSave(() => onReview(programId, reviewLessonId, claimId)) : undefined;
  // After a new source re-checked the waiting claims: the one held lesson's review, else the Lessons tab with its Review buttons.
  const openHeldReview = () => {
    const held = [...new Set(currentPreparationJobs(preparationPlan.data?.jobs ?? []).flatMap(heldLessonIds))];
    if (held.length === 1 && openReview) openReview(program.summary.id, held[0]); else selectTab('lessons');
  };

  if (reviewingTopics) return <TopicsReviewScreen program={program} onBack={() => setReviewingTopics(false)} />;

  return (
    <ProgramTangents
      program={program}
      currentModuleId={currentModule?.id ?? null}
      currentLessonId={currentLesson?.id ?? null}
      initialTangentId={effectiveTangentId}
      onSelectLesson={(mId, lId) => {
        void afterNotebookSave(() => {
          setModuleId(mId);
          setLessonId(lId);
          activateTab('lessons');
        });
      }}
    >
      <div className="studio-workspace pb-12">
        <div className="studio-ws-header">
          {/* Row 1 (~44px): Left = Identity & Goal; Right = Progress pill, Topics & Primary Next-Step CTA */}
          <header className="studio-header-row-1">
            <div className="studio-header-identity">
              <button
                type="button"
                disabled={savingBeforeMove}
                onClick={() => void afterNotebookSave(onBack)}
                className="studio-course-back disabled:opacity-50"
              >
                <ArrowLeft size={14} aria-hidden="true" />
                <span>{savingBeforeMove ? 'Saving your work…' : 'All programs'}</span>
              </button>
              <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle" />
              {program.summary.status === 'draft' ? (
                <>
                  <span className="shrink-0 rounded-md bg-accent-muted px-2 py-0.5 text-[11px] font-semibold text-accent">Draft outline</span>
                  <h1 className="sr-only">{title || 'Untitled program'}</h1>
                  <label className="sr-only" htmlFor="program-title">Program title</label>
                  <input id="program-title" aria-label="Program title" value={title} onChange={(e) => setTitle(e.target.value)} className="studio-course-title-input" />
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
                <div className="studio-progress-pill" aria-label="Course progress">
                  <span className="studio-progress-pill-part">
                    <span>Lessons complete</span>
                    <strong>{completedCount}<span className="font-normal text-text-muted">/{allLessons.length}</span></strong>
                    <span className="studio-progress-pill-bar" aria-hidden="true">
                      <span style={{ width: `${allLessons.length ? (completedCount / allLessons.length) * 100 : 0}%` }} />
                    </span>
                  </span>
                  {quizzes.data && quizzes.data.quizzesTotal > 0 && (
                    <span className="studio-progress-pill-part">
                      <span aria-hidden="true" className="text-border-strong">·</span>
                      <span>Quizzes passed</span>
                      <strong>{quizzes.data.quizzesPassed}<span className="font-normal text-text-muted">/{quizzes.data.quizzesTotal}</span></strong>
                    </span>
                  )}
                </div>
                {topicsPlanned && (
                  <Button type="button" variant="outline" size="sm" disabled={savingBeforeMove} onClick={() => void afterNotebookSave(() => setReviewingTopics(true))} className="h-7 px-2.5 text-xs">
                    Review topics
                  </Button>
                )}
              </div>
              {activeProgram ? (
                <CourseCoach program={program} dueCount={memoryQuery.data?.dueCount ?? 0} disabled={savingBeforeMove || preparePending} onStep={goToStep} />
              ) : resume ? (
                <Button
                  type="button"
                  size="default"
                  aria-label={`Continue lesson: ${resume.lesson.title}`}
                  title={resume.lesson.title}
                  disabled={savingBeforeMove}
                  onClick={() => void afterNotebookSave(() => { setModuleId(resume.module.id); setLessonId(resume.lesson.id); setTab('lessons'); })}
                >
                  Continue lesson <ArrowRight size={14} />
                </Button>
              ) : null}
            </div>
          </header>

          {showCitations && <OutlineEvidenceStatus report={outlineEvidence} />}
          {program.summary.status === 'draft' && (
            <div className="studio-course-draft-actions">
              <p>{outlineBlocked ? 'Resolve the outline findings before starting this course.' : 'Starting prepares module 1 now, and each next module while you study.'}</p>
              <div className="flex items-center gap-3">
                {acceptError && <span role="alert" className="max-w-xs text-xs text-danger-fg">{acceptError}</span>}
                <Button type="button" disabled={acceptPending || outlineBlocked || !title.trim()} onClick={() => onAccept(title.trim())}>
                  {acceptPending ? 'Starting…' : 'Start this course'}
                </Button>
              </div>
            </div>
          )}
          <OutlineReviewPanel program={program} generation={outlineGeneration} repair={repair} />
          {!program.sources.length && !activeProgram && <p className="mt-2 text-xs leading-5 text-text-muted">Topic-based course · AI-authored from general knowledge. Add references in Sources to ground future lessons.</p>}
          {!activeProgram && <CoursePlanStatus programId={program.summary.id} className="mt-2" />}
          {!activeProgram && <CourseSyllabus program={program} moduleId={moduleId} evidence={visibleOutlineEvidence} onOpenCitation={openOutlineCitation} onSelect={openLesson} onSelectModule={openModule} renderTopics={(id) => <LessonTopics entry={topicsOf(id)} />} />}

          {/* Row 2 (~40px): Clean underline tabs dock + clustered course utilities */}
          <nav aria-label="Module workspace" className="studio-workspace-tabs">
            <NavigationTabs
              label="Program workspace"
              value={practiceTab ? 'workbench' : tab}
              disabled={savingBeforeMove}
              options={primary
                .filter((item) => activeProgram || item.id === 'lessons' || item.id === 'sources')
                .map((item) => ({
                  ...item,
                  badge: item.id === 'recall' && memoryQuery.data?.dueCount ? memoryQuery.data.dueCount : undefined,
                }))}
              onValueChange={selectTab}
              onReselect={(id) => { if (id === 'workbench') practiceView.openHome(); }}
              idPrefix="workspace-tab"
              panelId="workspace-panel"
              actions={
                <div className="ml-auto flex flex-wrap items-center gap-1 py-1">
                  <div className="inline-flex items-center gap-0.5">
                    {activeProgram && <CourseSyllabus compact program={program} moduleId={moduleId} evidence={visibleOutlineEvidence} onOpenCitation={openOutlineCitation} onSelect={openLesson} onSelectModule={openModule} />}
                    <ProgramTangentsTrigger />
                  </div>
                  {activeProgram && <span aria-hidden="true" className="mx-1 h-4 w-px bg-border-subtle" />}
                  {activeProgram && <StudyHabitsBar compact onSelectFramework={handleSelectFramework} />}
                  <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border-subtle" />
                  <div className="relative">
                    <button
                      ref={moreButtonRef}
                      type="button"
                      aria-haspopup="menu"
                      aria-expanded={moreOpen}
                      aria-current={['plan', 'canvas', 'portability'].includes(tab) ? 'page' : undefined}
                      aria-controls="workspace-more-menu"
                      onClick={() => setMoreOpen((value) => !value)}
                      className={`inline-flex h-8 items-center gap-1 rounded-lg px-2.5 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
                        ['plan', 'canvas', 'portability'].includes(tab)
                          ? 'bg-accent-muted text-accent'
                          : 'text-text-secondary hover:bg-surface-raised hover:text-text-primary'
                      }`}
                    >
                      More <ChevronDown size={13} aria-hidden="true" className={`transition-transform ${moreOpen ? 'rotate-180' : ''}`} />
                    </button>
                    {moreOpen && (
                      <div
                        id="workspace-more-menu"
                        ref={moreMenuRef}
                        role="menu"
                        aria-label="More workspace tools"
                        onKeyDown={(event) => {
                          if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
                          event.preventDefault();
                          const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
                          const index = items.indexOf(document.activeElement as HTMLButtonElement);
                          const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (index + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
                          items[next]?.focus();
                        }}
                        className="surface-pop absolute right-0 top-full z-30 mt-1 w-48 rounded-xl bg-surface-overlay p-1 shadow-lg"
                      >
                        {(activeProgram
                          ? [{ id: 'plan' as const, label: 'Plan' }, { id: 'canvas' as const, label: 'Canvas' }, { id: 'portability' as const, label: 'Import & export' }]
                          : [{ id: 'portability' as const, label: 'Import & export' }]
                        ).map((item) => (
                          <button
                            key={item.id}
                            type="button"
                            role="menuitem"
                            aria-current={tab === item.id ? 'page' : undefined}
                            onClick={() => selectMoreTab(item.id)}
                            className={`flex h-8 w-full items-center rounded-lg px-2.5 text-left text-ui transition-colors focus-visible:bg-surface-raised focus-visible:outline-hidden ${
                              tab === item.id
                                ? 'bg-accent-muted font-medium text-accent'
                                : 'text-text-primary hover:bg-surface-raised'
                            }`}
                          >
                            {item.label}
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                </div>
              }
            />
          </nav>

          {/* Row 3 (~38px): Left = Module/Lesson navigation & Module details; Right = Preparation cluster | View options cluster */}
          <div className="studio-context-strip">
            <div className="studio-context-strip-left">
              <h2 className="sr-only">{currentModule?.title}</h2>
              <CourseNavigator
                modules={program.modules}
                moduleId={currentModule?.id ?? ''}
                lessonId={currentLesson?.id ?? ''}
                disabled={savingBeforeMove}
                onModuleChange={openModule}
                onLessonChange={(id) => void afterNotebookSave(() => setLessonId(id))}
              />
              <Popover>
                <PopoverTrigger className="group inline-flex h-7 shrink-0 items-center gap-1 rounded-md border border-border-subtle bg-surface px-2.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-default hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">
                  Module details <ChevronDown size={12} aria-hidden="true" className="text-text-muted transition group-data-[state=open]:rotate-180" />
                </PopoverTrigger>
                <PopoverContent align="start" collisionPadding={16} className="w-[min(24rem,calc(100vw-2rem))] text-xs">
                  {currentModule?.summary && <p className="mb-2 text-xs leading-5 text-text-secondary">{currentModule.summary}</p>}
                  {showCitations && currentModule && (
                    <OutlineCitation citation={findOutlineCitation(visibleOutlineEvidence, 'module_summary', currentModule.id, currentModule.summary)} onOpen={openOutlineCitation} className="mb-3" />
                  )}
                  <h3 className="text-xs font-semibold text-text-primary">Outcomes</h3>
                  <ul className="mt-2 space-y-2.5 text-xs leading-5 text-text-secondary">
                    {currentModule?.outcomes.map((outcome, index) => (
                      <li key={outcome}>
                        <div className="flex gap-2"><span aria-hidden="true">•</span><span>{outcome}</span></div>
                        {showCitations && <OutlineCitation citation={findOutlineCitation(visibleOutlineEvidence, 'outcome', currentModule.id, outcome, index)} onOpen={openOutlineCitation} className="ml-4" />}
                      </li>
                    ))}
                  </ul>
                </PopoverContent>
              </Popover>
            </div>

            <div className="studio-context-strip-right">
              {activeProgram && (
                <div className="inline-flex flex-wrap items-center gap-1.5" role="group" aria-label="Lesson preparation controls">
                  {courseLine && (
                    <span className="inline-flex flex-wrap items-center gap-1.5 text-[11px] text-text-tertiary">
                      <span>{courseLine}</span>
                      {paceMinutes != null && <span className="text-text-muted">{paceLine(paceMinutes)}</span>}
                    </span>
                  )}
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setControlCenterOpen(true)}
                    className="h-7 gap-1.5 px-2.5 text-xs"
                  >
                    <SlidersHorizontal size={12} aria-hidden="true" />
                    <span>Preparation</span>
                    {preparationAttentionCount > 0 && (
                      <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-accent-muted px-1 text-[10px] font-semibold tabular-nums text-accent">
                        {preparationAttentionCount}
                      </span>
                    )}
                  </Button>
                  {preparationMinimized && hasPreparationBanner && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-label="Show lesson preparation"
                      title="Show preparation banner"
                      onClick={() => setPreparationMinimized(false)}
                      className="h-7 gap-1 px-2 text-xs text-text-secondary hover:text-text-primary"
                    >
                      <span>Show status</span>
                      <ChevronDown size={12} aria-hidden="true" />
                    </Button>
                  )}
                  {onPrepareModule && currentModule && unqueuedInModule.length > 0 && (
                    <Button type="button" variant="outline" size="sm" disabled={preparePending || Boolean(waitsForIndex)} onClick={() => { setPreparationMinimized(false); onPrepareModule(currentModule); }} className="h-7 px-2.5 text-xs">
                      Prepare all lessons
                    </Button>
                  )}
                </div>
              )}
              {activeProgram && <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border-subtle" />}
              <div role="group" aria-label="View options" className="inline-flex items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken/70 p-0.5">
                <EditModeToggle size="sm" className="h-6 rounded-md border-transparent bg-transparent px-2 text-xs shadow-none hover:bg-surface hover:border-transparent" />
                <CitationVisibilityToggle className="min-h-6 h-6 rounded-md border-transparent bg-transparent px-2 text-xs shadow-none hover:bg-surface hover:border-transparent" />
                {tab === 'lessons' && (
                  <Button
                    variant="ghost"
                    size="sm"
                    type="button"
                    aria-pressed={contextVisible}
                    disabled={savingBeforeMove}
                    onClick={() => void afterNotebookSave(() => setContextVisible((visible) => !visible))}
                    className={`studio-context-toggle h-6 rounded-md px-2 text-xs disabled:opacity-50 ${contextVisible ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-secondary hover:bg-surface hover:text-text-primary'}`}
                    title={contextVisible ? 'Hide lesson outline and notes' : 'Show lesson outline and notes'}
                  >
                    {contextVisible ? <PanelRightClose size={13} /> : <PanelRightOpen size={13} />}
                    <span className="hidden sm:inline">Outline & notes</span>
                  </Button>
                )}
              </div>
            </div>
          </div>
        </div>

        <div className="grid min-w-0 grid-cols-1 gap-2">
      <main className="min-w-0"><section id="workspace-panel" tabIndex={-1} aria-label="Program workspace content" className="studio-workspace-panel">

        {activeProgram && tab === 'starting_point' && <div className="mt-4"><StartingPointPanel programId={program.summary.id} onStudy={(lessonId) => goToStep({ kind: 'lesson', title: '', reason: '', lessonId })} onChallenge={(lessonId) => goToStep({ kind: 'assessment', title: '', reason: '', lessonId })} /></div>}
        <CourseIndexNotice programId={program.summary.id} />
        {/* The full panel belongs to Lessons; elsewhere one line keeps the tab's own content in view. */}
        {activeProgram && !preparationMinimized && (tab === 'lessons'
          ? <LessonPreparationStatus job={preparationJob} queuedMore={queuedMore} failedJobs={failedPreparationJobs} pending={preparePending} programId={program.summary.id} revision={program.summary.revision} error={prepareError?.message} expanded={preparationExpanded} onExpandedChange={setPreparationExpanded} lessonTitles={lessonTitles} onReview={openReview} onManageQueue={() => setControlCenterOpen(true)} dismissedJobIds={dismissedJobIds} onDismissJobs={dismissPreparationJobs} onMinimize={() => setPreparationMinimized(true)} />
          : <LessonPreparationLine job={preparationJob} queuedMore={queuedMore} failedCount={failedPreparationJobs.length} pending={preparePending} programId={program.summary.id} error={prepareError?.message} onView={() => selectTab('lessons')} onManageQueue={() => setControlCenterOpen(true)} onMinimize={() => setPreparationMinimized(true)} />)}
        {activeProgram && preparationPlan.isError && preparePending && <p role="alert" className="my-3 text-sm text-danger-fg">Progress could not be loaded. <button type="button" className="underline" onClick={() => void preparationPlan.refetch()}>Retry progress</button></p>}
        {tab === 'lessons' && <div className="studio-lessons">{activeProgram && hasUnpreparedLessons && <CoursePlanStatus programId={program.summary.id} />}{!currentModule?.lessons.length ? <p className="rounded-lg bg-surface p-6 text-sm text-text-muted">This module has no lessons in its outline.</p> : currentModule.lessons.map((lesson, index) => <LessonCard key={lesson.id} lesson={lesson} number={`${program.modules.indexOf(currentModule) + 1}.${index + 1}`} moduleId={currentModule.id} outlineEvidence={visibleOutlineEvidence} onOpenOutlineCitation={openOutlineCitation} program={program} selected={lesson.id === lessonId} isCurrent={lesson.id === program.summary.currentLessonId || (lesson.id === resume?.lesson.id && !program.summary.currentLessonId)} pending={completePending || (lesson.preparation === 'outline' && preparePending)} onPrepare={() => { setPreparationMinimized(false); onPrepare(lesson); }} onComplete={() => onComplete(lesson)} onSelect={() => afterNotebookSave(() => setLessonId(lesson.id))} onPractice={() => void afterNotebookSave(() => { setLessonId(lesson.id); setTab('workbench'); practiceView.openHome(); })} onReview={openReview} contextVisible={contextVisible} onSources={() => selectTab('sources')} topics={activeProgram ? <LessonTopics entry={topicsOf(lesson.id)} /> : undefined}
          notebook={activeProgram && lesson.id === lessonId ? <NotebookPanel compact enabled program={program} lessonId={lesson.id} memory={memoryQuery.data} memoryLoading={memoryQuery.isLoading} memoryError={memoryQuery.error?.message} onRetryMemory={() => void memoryQuery.refetch()} drafts={notebookDrafts} setDraft={(key, draft) => setNotebookDrafts((current) => ({ ...current, [key]: draft }))} onOpenNotebook={() => selectTab('notebook')} /> : undefined}
          quizCallout={activeProgram && lesson.preparation === 'ready' ? <LessonQuizCallout program={program} lesson={lesson} onOpenForm={openQuiz} onViewResult={openQuiz} /> : null} />)}</div>}
        {activeProgram && tab === 'lessons' && <nav aria-label="Module milestones" className="studio-milestones flex flex-wrap items-center gap-1 text-sm"><span className="px-3 text-text-secondary"><span className="mr-1.5 text-xs font-semibold tabular-nums text-accent">01</span>Learn · {currentModule?.lessons.filter((item) => item.completed).length ?? 0} of {currentModule?.lessons.length ?? 0} complete</span><button type="button" onClick={() => selectTab('workbench')} className="min-h-10 rounded-full px-3 text-left text-text-secondary hover:bg-bg hover:text-text-primary disabled:opacity-50"><span className="mr-1.5 text-xs font-semibold tabular-nums text-accent">02</span>Apply →</button>{currentModule && <ModuleTestCallout program={program} module={currentModule} onOpenForm={openQuiz} onShowTest={() => showModuleTest(currentModule.id)} />}<button type="button" disabled={!currentModule?.lessons.some((item) => item.preparation === 'ready')} onClick={() => void afterNotebookSave(() => {
          if (!currentModule) return;
          const anchor = [...currentModule.lessons].reverse().find((item) => item.preparation === 'ready');
          if (!anchor) return;
          setLessonId(anchor.id);
          const finalModule = currentModule.id === program.modules.at(-1)?.id;
          const scope = finalModule ? program.modules : [currentModule];
          practiceView.openActivity(null, { id: crypto.randomUUID(), kind: 'code_lab', brief: `Create a ${finalModule ? 'final capstone integrating the complete course' : 'module project'} for ${program.summary.goal}. Project progression: ${scope.map((item) => item.project ? `${item.project.title}: ${item.project.brief} Deliverables: ${item.project.deliverables.join('; ')}. Success criteria: ${item.project.successCriteria.join('; ')}` : item.summary).join(' | ')}. Each milestone must extend the same project artifact and include a revision after feedback. Outcomes: ${scope.flatMap((item) => item.outcomes).join('; ')}. Require a concrete artifact, milestones, constraints, an explicit grading rubric, and a reflection on tradeoffs. Build on these lessons: ${scope.flatMap((item) => item.lessons.map((lesson) => lesson.title)).join('; ')}.` });
          activateTab('workbench');
        })} title="A project brief shaped by these outcomes, with deliverables and a rubric." className="min-h-10 rounded-full px-3 text-left text-text-secondary hover:bg-bg hover:text-text-primary disabled:opacity-50"><span className="mr-1.5 text-xs font-semibold tabular-nums text-accent">04</span>{currentModule?.id === program.modules.at(-1)?.id ? 'Build your capstone →' : 'Build a module project →'}</button></nav>}
        {activeProgram && tab === 'plan' && <div className="mt-5"><PlanPanel programId={program.summary.id} onStartingPoint={() => selectTab('starting_point')} /></div>}
        {tab === 'portability' && <div className="mt-5"><PortabilityPanel programId={program.summary.id} onImported={handleImported} /></div>}
        {activeProgram && (practiceTab || practiceView.visited.size > 0) && (
          <div id="practice-content" role="tabpanel" tabIndex={0} aria-labelledby="workspace-tab-workbench" hidden={!practiceTab} className="mt-5">
            <PracticeArea program={program} currentLesson={currentLesson} currentModule={currentModule} view={practiceView} />
          </div>
        )}
        {activeProgram && tab === 'quizzes' && <div className="mt-4" role="tabpanel" aria-labelledby="workspace-tab-quizzes"><QuizzesOverview program={program} formId={quizFormId} onFormIdChange={setQuizFormId} focusModuleId={quizModuleFocus}
          onOpenLesson={(lessonId) => { const target = allLessons.find(({ lesson }) => lesson.id === lessonId); if (target) void afterNotebookSave(() => { setModuleId(target.module.id); setLessonId(lessonId); activateTab('lessons'); }); }}
          completionFor={(lessonId) => { const target = allLessons.find(({ lesson }) => lesson.id === lessonId)?.lesson; return target ? { completed: target.completed, pending: completePending, onComplete: () => onComplete(target) } : undefined; }} /></div>}
        {tab === 'sources' && (
          <div className="mt-5 space-y-4">
            {program.summary.status === 'active' ? (
              <>
                <div role="group" aria-label="Sources view" className="inline-flex flex-wrap gap-1 rounded-lg border border-border-subtle bg-surface-sunken/80 p-1 text-xs">
                  <button
                    type="button"
                    aria-pressed={sourcesView === 'library'}
                    onClick={() => setSourcesView('library')}
                    className={`rounded-md px-3 py-1.5 text-xs font-medium transition-colors ${
                      sourcesView === 'library' ? 'bg-surface text-text-primary shadow-xs' : 'text-text-secondary hover:text-text-primary'
                    }`}
                  >
                    Source library
                  </button>
                  <button
                    type="button"
                    aria-pressed={sourcesView === 'maintenance'}
                    onClick={() => setSourcesView('maintenance')}
                    className={`rounded-md px-3 py-1.5 text-xs font-medium transition-colors ${
                      sourcesView === 'maintenance' ? 'bg-surface text-text-primary shadow-xs' : 'text-text-secondary hover:text-text-primary'
                    }`}
                  >
                    Reconnect quotes & versions
                  </button>
                </div>
                {sourcesView === 'library' ? (
                  <SourcesPanel programId={program.summary.id} onOpenReview={openHeldReview} />
                ) : (
                  <SourceMaintenancePanel programId={program.summary.id} />
                )}
              </>
            ) : (
              <div className="rounded-xl border border-dashed border-border bg-bg p-6">
                <h3 className="font-serif text-xl text-text-primary">Accept this outline to open its source library</h3>
                <p className="mt-2 max-w-2xl text-sm leading-6 text-text-secondary">The outline’s original material is shown in each citation. After acceptance, you can add program-scoped snapshots, read saved versions, search their text, and review changes here.</p>
              </div>
            )}
          </div>
        )}
        {activeProgram && tab === 'tutor' && <TutorPanel program={program} lesson={currentLesson} onCourseChanged={clearNotebookDrafts} onActiveChatChange={setTutorChatId} />}
        {activeProgram && tab === 'notebook' && <div className="mt-5"><NotebookPanel enabled program={program} lessonId={currentLesson?.id} memory={memoryQuery.data} memoryLoading={memoryQuery.isLoading} memoryError={memoryQuery.error?.message} onRetryMemory={() => void memoryQuery.refetch()} drafts={notebookDrafts} setDraft={(key, draft) => setNotebookDrafts((current) => ({ ...current, [key]: draft }))} /></div>}
        {activeProgram && canvasOpened && tab === 'canvas' && <div className="mt-5"><Suspense fallback={<div role="status" className="rounded-xl border border-border bg-surface p-8 text-sm text-text-muted">Opening Canvas…</div>}><LazyCanvasPanel programId={program.summary.id} lessonId={currentLesson?.id} lessonTitle={currentLesson?.title ?? 'Learning canvas'} theme={theme} enabled lesson={currentLesson} /></Suspense></div>}
        {activeProgram && tab === 'recall' && (
          <ProgramRecallTab
            program={program}
            currentLesson={currentLesson}
            recallView={recallView}
            onRecallViewChange={setRecallView}
            memory={memoryQuery.data}
            memoryLoading={memoryQuery.isLoading}
            memoryError={memoryQuery.error?.message}
            onRetryMemory={() => void memoryQuery.refetch()}
          />
        )}
        {activeInlineError && activeInlineError !== dismissedInlineError && tab === 'lessons' && (
          <div className="mt-3 flex items-start justify-between gap-2 rounded-xl border border-danger-muted bg-danger-muted/30 px-3.5 py-2.5">
            <PlainError error={activeInlineError} className="min-w-0 flex-1" />
            <button
              type="button"
              onClick={() => setDismissedInlineError(activeInlineError)}
              aria-label="Dismiss error"
              title="Dismiss"
              className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-text-muted transition-colors hover:bg-surface hover:text-text-primary"
            >
              <X size={13} aria-hidden="true" />
            </button>
          </div>
        )}
      </section></main>

      <details className="studio-course-provenance border border-border px-4"><summary className="min-h-11 cursor-pointer py-3 text-sm font-semibold text-text-secondary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-accent">Progress, source materials & authorship</summary><div className="grid gap-3 pb-4 md:grid-cols-2 xl:grid-cols-3"><section className="rounded-xl border border-border bg-bg p-4"><div className="text-sm font-medium text-text-muted">Outcome evidence</div><h3 className="mt-1 font-serif text-lg text-text-primary">Where you are</h3><p className="mt-1 text-sm leading-5 text-text-muted">Different signals answer different questions.</p><div className="mt-3 space-y-3">{[{ label: 'Encountered', value: `${readyCount} of ${allLessons.length}`, detail: 'Lessons prepared' }, { label: 'Checked', value: quizzes.data ? `${quizzes.data.quizzesPassed} of ${quizzes.data.quizzesTotal}` : '—', detail: 'Lesson quizzes passed' }, { label: 'Demonstrated', value: quizzes.data ? `${testsPassed} of ${quizzes.data.modules.length}` : '—', detail: 'Module tests passed' }, { label: 'Due for recheck', value: !activeProgram ? 'After acceptance' : memoryQuery.isError ? 'Unavailable' : memoryQuery.data ? `${memoryQuery.data.dueCount} due` : 'Loading', detail: !activeProgram ? 'Review scheduling starts with accepted work' : memoryQuery.isError ? 'Could not load the review schedule' : 'FSRS 6 review schedule' }].map((row) => <div key={row.label} className="border-t border-border pt-2 first:border-0 first:pt-0"><div className="flex items-baseline justify-between gap-2"><span className="text-sm font-medium text-text-secondary">{row.label}</span><span className="text-sm font-semibold tabular-nums text-text-primary">{row.value}</span></div><div className="mt-0.5 text-sm text-text-muted">{row.detail}</div></div>)}</div><p className="mt-3 rounded-lg bg-surface px-3 py-2 text-sm leading-5 text-text-secondary">A quiz result is evidence from one attempt; it does not establish mastery or job readiness.</p></section>
      <section className="rounded-xl border border-border bg-bg p-4"><h3 className="text-sm font-medium text-text-primary">Source materials</h3><p className="mt-1 text-sm leading-5 text-text-secondary">{program.sources.length ? `${program.sources.length} original ${program.sources.length === 1 ? 'source snapshot' : 'source snapshots'} grounding this program.` : 'No source snapshots are attached.'}</p><OutlineReviewPanel program={program} generation={outlineGeneration} repair={repair} placement="provenance" />{program.summary.status === 'active' && <button type="button" disabled={savingBeforeMove} onClick={() => selectTab('sources')} className="mt-3 inline-flex min-h-11 items-center text-sm font-semibold text-accent hover:underline disabled:opacity-50">Open source library <ArrowRight size={15} className="ml-1" /></button>}{program.sources.length > 0 && <details className="mt-3"><summary className="min-h-11 cursor-pointer py-2 text-sm text-text-muted">Original outline excerpts</summary><SourceLine ids={program.sources.map((item) => item.id)} sources={program.sources} /></details>}</section>
      <section className="rounded-xl border border-border-subtle bg-bg p-4"><h3 className="text-sm font-medium text-text-primary">Course authorship</h3><p className="mt-2 text-sm leading-5 text-text-secondary">Generated with {program.modelName || 'the selected model'}{program.sources.length ? ' using your chosen sources' : ' from general knowledge'}. {!program.sources.length ? 'Topic-based course — add references in Sources to ground future lessons. ' : ''}The outline is saved before review. Corrections are rechecked and unresolved findings remain available for repair. Lesson material receives its own review and source checks. Lesson answer keys are model-authored and shown after submission.</p></section></div></details>
    </div>
  </div>
  {activeProgram && (
    <LessonPreparationControlCenter
      open={controlCenterOpen}
      onOpenChange={setControlCenterOpen}
      program={program}
      planJobs={planJobs}
      programRevision={Math.max(program.summary.revision, preparationPlan.data?.programRevision ?? program.summary.revision)}
      waitsForIndex={waitsForIndex}
      paceMinutes={paceMinutes}
      onOpenLesson={openLesson}
      onReview={openReview}
    />
  )}
  </ProgramTangents>
  );
}
