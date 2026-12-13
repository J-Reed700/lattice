import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ArrowRight } from 'lucide-react';

import { Button } from '@/components/ui/button';
import {
  DEFAULT_CHAT_EXPAND_STAGE,
  cycleChatExpandStage,
  isChatWidescreen,
  type ChatExpandStage,
} from '@/features/chat/model/chatExpand';
import { useLearningOutlineEvidence } from '@/features/learning/api/evidenceQueries';
import { learningQuizOverviewKey } from '@/features/learning/api/learningQueryKeys';
import { CourseCoach } from '@/features/learning/curriculum/CourseCoach';
import { LessonTopics } from '@/features/learning/curriculum/coursePlan/PlannedTopics';
import { TopicsReviewScreen } from '@/features/learning/curriculum/coursePlan/TopicsReviewScreen';
import { plannedTopicsOf, useCoursePlan } from '@/features/learning/curriculum/coursePlan/useCoursePlan';
import { type CourseStep } from '@/features/learning/curriculum/courseProgress';
import { CourseProvenance } from '@/features/learning/curriculum/CourseProvenance';
import { CourseSyllabus } from '@/features/learning/curriculum/CourseSyllabus';
import { InlineErrorBanner } from '@/features/learning/curriculum/InlineErrorBanner';
import { LessonsTab } from '@/features/learning/curriculum/LessonsTab';
import { moduleProjectBrief } from '@/features/learning/curriculum/moduleProject';
import { OutlineEvidenceStatus } from '@/features/learning/curriculum/OutlineEvidence';
import { type OutlineOperation } from '@/features/learning/curriculum/OutlineReviewPanel';
import { PlanPanel } from '@/features/learning/curriculum/PlanPanel';
import { PreparationNotice } from '@/features/learning/curriculum/PreparationNotice';
import { ProgramRecallTab } from '@/features/learning/curriculum/ProgramRecallTab';
import { SourcesTab } from '@/features/learning/curriculum/SourcesTab';
import { StartingPointPanel } from '@/features/learning/curriculum/StartingPointPanel';
import { useImportedCourse } from '@/features/learning/curriculum/useImportedCourse';
import { useLearningPlan } from '@/features/learning/curriculum/useLearningPlan';
import { useWorkspaceNavigation } from '@/features/learning/curriculum/useWorkspaceNavigation';
import { WorkspaceContextStrip, type PreparationControls } from '@/features/learning/curriculum/WorkspaceContextStrip';
import { WorkspaceHeader, type DraftAcceptance } from '@/features/learning/curriculum/WorkspaceHeader';
import { panelNaming, WORKSPACE_PANEL_ID } from '@/features/learning/curriculum/workspaceTabModel';
import { WorkspaceTabs } from '@/features/learning/curriculum/WorkspaceTabs';
import { type FrameworkAction } from '@/features/learning/habits';
import { LessonPreparationControlCenter } from '@/features/learning/lessons/LessonPreparationControlCenter';
import { currentPreparationJobs, heldLessonIds } from '@/features/learning/lessons/review/claimReviewPresentation';
import { usePreparationBannerState } from '@/features/learning/lessons/usePreparationBannerState';
import { NotebookPanel } from '@/features/learning/memory/MemoryPanels';
import { useNotebookDrafts } from '@/features/learning/memory/notebookDrafts';
import { useLearningMemory } from '@/features/learning/memory/useLearningMemory';
import { PortabilityPanel } from '@/features/learning/portability/PortabilityPanel';
import { PracticeArea } from '@/features/learning/practice/home/PracticeArea';
import { QuizzesOverview } from '@/features/learning/quizzes/QuizzesOverview';
import { useQuizOverview } from '@/features/learning/quizzes/useQuizzes';
import { CourseIndexNotice } from '@/features/learning/sources/CourseIndexNotice';
import { useCourseIndexOpen, useEvidenceWaitsForIndex } from '@/features/learning/sources/useCourseIndexStatus';
import { useSavedSourceReader } from '@/features/learning/sources/useSavedSourceReader';
import { ProgramTangents } from '@/features/learning/tangents/ProgramTangents';
import { TutorPanel } from '@/features/learning/tutor/TutorPanel';
import { useRepairLearningOutline } from '@/features/learning/workspace/useLearningStudio';
import { useReaderClosesWithOwner } from '@/features/reading/hooks/useReaderClosesWithOwner';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { useEffectiveTheme } from '@/hooks/useApplyTheme';
import type { LearningLessonDto, LearningModuleDto, LearningOutlineCitationDto, LearningProgramDto } from '@/lib/bindings';
import type { StudyDestination } from '@/lib/studyActivity';
import { cn } from '@/lib/utils';

const LazyCanvasPanel = lazy(() => import('@/features/learning/canvas/CanvasPanel'));

/** How a course's lesson preparation is started, and how the lessons it prepares are opened. */
export interface PreparationActions {
  onPrepare: (lesson: LearningLessonDto) => void;
  onPrepareModule?: (module: LearningModuleDto) => void;
  /** Called when the learner opens a prepared lesson, so the course can prepare ahead of it. */
  onLessonOpened?: (lessonId: string) => void;
  pending: boolean;
  error?: Error;
}

/** How a lesson is marked complete. */
export interface CompletionActions {
  onComplete: (lesson: LearningLessonDto) => void;
  pending: boolean;
  error?: Error;
}

export interface ProgramWorkspaceProps {
  program: LearningProgramDto;
  destination?: StudyDestination;
  outlineGeneration?: OutlineOperation;
  initialTangentId?: string | null;
  onBack: () => void;
  /** Opens another course, e.g. the copy an import just created. */
  onOpenProgram: (programId: string) => void;
  /** Opens a lesson's claim review screen (UI design §2.3). */
  onReview?: (programId: string, lessonId: string, claimId?: string) => void;
  /** Reports active tab / Tutor chat changes so ReaderPane can reset on switch. */
  onReaderContextChange?: (context: string) => void;
  /** Starting a draft course. */
  acceptance: DraftAcceptance;
  preparation: PreparationActions;
  completion: CompletionActions;
}

function focusQuizCallout(lessonId: string) {
  const callout = document.getElementById(`quiz-callout-${lessonId}`);
  callout?.scrollIntoView({ block: 'center', behavior: 'smooth' });
  callout?.focus({ preventScroll: true });
}

export function ProgramWorkspace({ program, destination, outlineGeneration, initialTangentId, onBack, onOpenProgram, onReview, onReaderContextChange, acceptance, preparation, completion }: ProgramWorkspaceProps) {
  const programId = program.summary.id;
  const activeProgram = program.summary.status === 'active';
  const nav = useWorkspaceNavigation(program, destination);
  const { tab, practiceView, savingBeforeMove, afterSaving, activateTab, selectTab, selectMoreTab, discardOpenViews } = nav;
  const [tutorChatId, setTutorChatId] = useState<string | null>(null);
  const [tutorExpandStage, setTutorExpandStage] = useState<ChatExpandStage>(DEFAULT_CHAT_EXPAND_STAGE);
  const activeTutorStage: ChatExpandStage = activeProgram && tab === 'tutor' ? tutorExpandStage : DEFAULT_CHAT_EXPAND_STAGE;
  const halfTutor = activeTutorStage === 'half';
  const wideTutor = isChatWidescreen(activeTutorStage);
  useEffect(() => {
    if (tab !== 'tutor') setTutorExpandStage(DEFAULT_CHAT_EXPAND_STAGE);
  }, [tab]);
  useEffect(() => {
    onReaderContextChange?.(`${tab}:${tab === 'tutor' ? (tutorChatId ?? '') : ''}`);
  }, [onReaderContextChange, tab, tutorChatId]);
  const [controlCenterOpen, setControlCenterOpen] = useState(false);
  const [reviewingTopics, setReviewingTopics] = useState(false);
  const [contextVisible, setContextVisible] = useState(true);
  const [title, setTitle] = useState(program.summary.title);
  const notebookDrafts = useNotebookDrafts();
  const { clear: clearNotebookDrafts } = notebookDrafts;
  // Import flushes pending saves first. Retained workbenches must now discard
  // local session selections and saved lab snapshots, even when IDs/revisions
  // match the replaced course. The import panel itself stays open.
  const replaced = useCallback(() => {
    discardOpenViews();
    clearNotebookDrafts();
  }, [clearNotebookDrafts, discardOpenViews]);
  const handleImported = useImportedCourse({ programId, onOpenProgram, onReplaced: replaced });
  const repair = useRepairLearningOutline(programId);
  const coursePlan = useCoursePlan(programId).data;
  const topicsPlanned = coursePlan?.state === 'planned';
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const outlineReader = useSavedSourceReader(programId);
  const outlineOwner = `outline:${programId}`;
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
  const outlineEvidence = useLearningOutlineEvidence(programId, program.summary.revision, showCitations && program.sources.length > 0);
  const visibleOutlineEvidence = showCitations && !outlineEvidence.isError ? outlineEvidence.data : null;
  const allLessons = program.modules.flatMap((m) => m.lessons.map((lesson) => ({ module: m, lesson })));
  const preparationPlan = useLearningPlan(activeProgram ? programId : '', preparation.pending);
  const planJobs = useMemo(() => preparationPlan.data?.jobs ?? [], [preparationPlan.data?.jobs]);
  const banner = usePreparationBannerState(program, planJobs, preparation.pending, activeProgram);
  const { preparationModel, preparationMinimized, setPreparationMinimized } = banner;
  // A course step that would prepare a lesson only opens it while the course's references index.
  // While the workspace is open, the course's index embeds first.
  useCourseIndexOpen(programId);
  const waitsForIndex = useEvidenceWaitsForIndex(programId);
  const memory = useLearningMemory(programId, activeProgram);
  const dueCount = memory.data?.dueCount ?? 0;
  const theme = useEffectiveTheme();
  const currentModule = program.modules.find((m) => m.id === nav.moduleId) ?? program.modules[0];
  const currentModuleGroup = preparationModel.modules.find((group) => group.module.id === currentModule?.id);
  const unqueuedInModule = (currentModuleGroup?.rows ?? [])
    .filter((row) => !row.lesson.completed && (row.status === 'not_started' || row.status === 'paused' || row.status === 'failed'))
    .map((row) => row.lesson);
  const currentLesson = nav.lessonId ? (currentModule?.lessons.find((l) => l.id === nav.lessonId) ?? currentModule?.lessons[0]) : undefined;
  const lessonOpened = useRef(preparation.onLessonOpened);
  lessonOpened.current = preparation.onLessonOpened;
  const openedLessonId = currentLesson?.id;
  const openedPreparation = currentLesson?.preparation;
  useEffect(() => {
    if (activeProgram && openedLessonId && openedPreparation === 'ready') lessonOpened.current?.(openedLessonId);
  }, [activeProgram, programId, openedLessonId, openedPreparation]);
  const completedCount = allLessons.filter(({ lesson }) => lesson.completed).length;
  const readyCount = allLessons.filter(({ lesson }) => lesson.preparation === 'ready').length;
  const quizzes = useQuizOverview(programId, activeProgram);
  const queryClient = useQueryClient();
  // A prepared or replaced lesson changes what its quiz can ask.
  useEffect(() => { void queryClient.invalidateQueries({ queryKey: learningQuizOverviewKey(programId) }); }, [queryClient, programId, program.summary.revision]);
  const resume = allLessons.find(({ lesson }) => lesson.id === program.summary.currentLessonId) ?? allLessons.find(({ lesson }) => !lesson.completed);

  const handleSelectFramework = (action: FrameworkAction) => {
    switch (action) {
      case 'recall-dump':
        nav.setRecallView('brain-dump');
        selectTab('recall');
        break;
      case 'spaced-repetition':
        nav.setRecallView('evolution');
        selectTab('recall');
        break;
      case 'feynman':
        practiceView.openAttempt('feynman');
        selectTab('workbench');
        break;
      case 'interleaving':
        nav.setRecallView('lesson');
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
  const preparationControls: PreparationControls | null = activeProgram ? {
    courseLine: banner.courseLine,
    paceMinutes: banner.paceMinutes,
    attentionCount: banner.preparationAttentionCount,
    bannerMinimized: preparationMinimized && banner.hasPreparationBanner,
    onManage: () => setControlCenterOpen(true),
    onShowBanner: () => setPreparationMinimized(false),
    prepareModule: preparation.onPrepareModule && currentModule && unqueuedInModule.length > 0
      ? { disabled: preparation.pending || Boolean(waitsForIndex), onPrepare: () => { setPreparationMinimized(false); preparation.onPrepareModule?.(currentModule); } }
      : null,
  } : null;

  const goToStep = (step: CourseStep) => {
    void afterSaving(() => {
      const target = allLessons.find(({ lesson }) => lesson.id === step.lessonId);
      if (target) nav.showLesson(target.module.id, target.lesson.id);
      if (step.kind === 'starting_point') activateTab('starting_point');
      else if (step.kind === 'assessment') { nav.setQuizFormId(step.formId ?? null); activateTab('quizzes'); }
      else if (step.kind === 'quiz' && target) { activateTab('lessons'); requestAnimationFrame(() => focusQuizCallout(target.lesson.id)); }
      else if (step.kind === 'assignment') activateTab('workbench');
      else if (step.kind === 'recall') activateTab('recall');
      else {
        activateTab('lessons');
        const targetRow = target ? preparationModel.rows.find((row) => row.lesson.id === target.lesson.id) : undefined;
        const targetActive = targetRow?.status === 'running' || targetRow?.status === 'queued';
        if (target?.lesson.preparation === 'outline' && !preparation.pending && !targetActive && !waitsForIndex) preparation.onPrepare(target.lesson);
        if (step.kind === 'guided' && target) requestAnimationFrame(() => document.getElementById(`guided-${target.lesson.id}`)?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
      }
    });
  };
  /** A project built from the module, on the last of its prepared lessons. */
  const buildProject = (module: LearningModuleDto) => void afterSaving(() => {
    const anchor = [...module.lessons].reverse().find((item) => item.preparation === 'ready');
    if (!anchor) return;
    nav.setLessonId(anchor.id);
    practiceView.openActivity(null, { id: crypto.randomUUID(), kind: 'code_lab', brief: moduleProjectBrief(program, module) });
    activateTab('workbench');
  });

  const lessonTitles = Object.fromEntries(allLessons.map(({ lesson }) => [lesson.id, lesson.title]));
  const openReview = onReview ? (reviewProgramId: string, reviewLessonId: string, claimId?: string) => void afterSaving(() => onReview(reviewProgramId, reviewLessonId, claimId)) : undefined;
  // After a new source re-checked the waiting claims: the one held lesson's review, else the Lessons tab with its Review buttons.
  const openHeldReview = () => {
    const held = [...new Set(currentPreparationJobs(preparationPlan.data?.jobs ?? []).flatMap(heldLessonIds))];
    if (held.length === 1 && openReview) openReview(programId, held[0]); else selectTab('lessons');
  };

  if (reviewingTopics) return <TopicsReviewScreen program={program} onBack={() => setReviewingTopics(false)} />;

  const memoryProps = { memory: memory.data, memoryLoading: memory.isLoading, memoryError: memory.error?.message, onRetryMemory: () => void memory.refetch() };
  const renderTopics = (lessonId: string) => <LessonTopics entry={plannedTopicsOf(coursePlan, lessonId)} />;
  const compactSyllabus = activeProgram
    ? <CourseSyllabus compact program={program} moduleId={nav.moduleId} evidence={visibleOutlineEvidence} onOpenCitation={openOutlineCitation} onSelect={nav.openLesson} onSelectModule={nav.openModule} />
    : null;
  const draftSyllabus = activeProgram
    ? null
    : <CourseSyllabus program={program} moduleId={nav.moduleId} evidence={visibleOutlineEvidence} onOpenCitation={openOutlineCitation} onSelect={nav.openLesson} onSelectModule={nav.openModule} renderTopics={renderTopics} />;

  return (
    <ProgramTangents
      program={program}
      currentModuleId={currentModule?.id ?? null}
      currentLessonId={currentLesson?.id ?? null}
      initialTangentId={initialTangentId ?? destination?.tangentId ?? null}
      onSelectLesson={(moduleId, lessonId) => {
        void afterSaving(() => {
          nav.showLesson(moduleId, lessonId);
          activateTab('lessons');
        });
      }}
    >
      <div
        data-tutor-expand-stage={activeProgram && tab === 'tutor' ? activeTutorStage : undefined}
        className={cn(
          'studio-workspace pb-12',
          halfTutor && 'studio-workspace--half',
          wideTutor && 'studio-workspace--wide',
        )}
      >
        <div className={wideTutor ? 'hidden' : undefined}>
          <WorkspaceHeader
          program={program}
          coursePlan={coursePlan}
          title={title}
          onTitleChange={setTitle}
          outlineGeneration={outlineGeneration}
          repair={repair}
          saving={savingBeforeMove}
          onBack={() => void afterSaving(onBack)}
          progress={{
            lessonsDone: completedCount,
            lessonsTotal: allLessons.length,
            quizzes: quizzes.data && quizzes.data.quizzesTotal > 0 ? { passed: quizzes.data.quizzesPassed, total: quizzes.data.quizzesTotal } : null,
          }}
          onReviewTopics={topicsPlanned ? () => void afterSaving(() => setReviewingTopics(true)) : null}
          next={activeProgram ? (
            <CourseCoach program={program} dueCount={dueCount} disabled={savingBeforeMove || preparation.pending} onStep={goToStep} />
          ) : resume ? (
            <Button
              type="button"
              size="default"
              aria-label={`Continue lesson: ${resume.lesson.title}`}
              title={resume.lesson.title}
              disabled={savingBeforeMove}
              onClick={() => void afterSaving(() => { nav.showLesson(resume.module.id, resume.lesson.id); activateTab('lessons'); })}
            >
              Continue lesson <ArrowRight size={14} />
            </Button>
          ) : null}
          evidenceStatus={showCitations ? <OutlineEvidenceStatus report={outlineEvidence} /> : null}
          acceptance={acceptance}
          syllabus={draftSyllabus}
        >
          {/* Row 2 (~40px): Clean underline tabs dock + clustered course utilities */}
          <WorkspaceTabs
            tab={tab}
            activeProgram={activeProgram}
            saving={savingBeforeMove}
            dueCount={dueCount}
            syllabus={compactSyllabus}
            onSelect={selectTab}
            onSelectMore={selectMoreTab}
            onReselect={(reselected) => { if (reselected === 'workbench') practiceView.openHome(); }}
            onSelectFramework={handleSelectFramework}
          />
          {/* Row 3 (~38px): Left = Module/Lesson navigation & Module details; Right = Preparation cluster | View options cluster */}
          <WorkspaceContextStrip
            tab={tab}
            modules={program.modules}
            module={currentModule}
            lessonId={currentLesson?.id ?? ''}
            disabled={savingBeforeMove}
            onModuleChange={nav.openModule}
            onLessonChange={(id) => void nav.selectLesson(id)}
            citations={{ show: showCitations, evidence: visibleOutlineEvidence, onOpen: openOutlineCitation }}
            preparation={preparationControls}
            contextVisible={contextVisible}
            onToggleContext={() => void afterSaving(() => setContextVisible((visible) => !visible))}
          />
        </WorkspaceHeader>
        </div>

        <div className={cn('grid min-w-0 grid-cols-1 gap-2', wideTutor && 'flex min-h-0 flex-1 flex-col')}>
          <main className={cn('min-w-0', wideTutor && 'flex min-h-0 flex-1 flex-col')}>
            <section
              id={WORKSPACE_PANEL_ID}
              role="tabpanel"
              tabIndex={-1}
              {...panelNaming(tab, activeProgram)}
              className={cn('studio-workspace-panel', wideTutor && 'flex min-h-0 flex-1 flex-col')}
            >
              {activeProgram && tab === 'starting_point' && (
                <div className="mt-4">
                  <StartingPointPanel programId={programId} onStudy={(lessonId) => goToStep({ kind: 'lesson', title: '', reason: '', lessonId })} onChallenge={(lessonId) => goToStep({ kind: 'assessment', title: '', reason: '', lessonId })} />
                </div>
              )}
              <CourseIndexNotice programId={programId} />
              <PreparationNotice
                program={program}
                onLessons={tab === 'lessons'}
                banner={banner}
                preparePending={preparation.pending}
                error={preparation.error}
                planFailed={preparationPlan.isError}
                lessonTitles={lessonTitles}
                onReview={openReview}
                onManageQueue={() => setControlCenterOpen(true)}
                onViewLessons={() => selectTab('lessons')}
                onRetryPlan={() => void preparationPlan.refetch()}
              />
              {tab === 'lessons' && (
                <LessonsTab
                  program={program}
                  coursePlan={coursePlan}
                  module={currentModule}
                  selectedLessonId={nav.lessonId}
                  resumeLessonId={resume?.lesson.id}
                  outlineEvidence={visibleOutlineEvidence}
                  onOpenOutlineCitation={openOutlineCitation}
                  renderTopics={renderTopics}
                  contextVisible={contextVisible}
                  memory={memory}
                  notebookDrafts={notebookDrafts}
                  preparePending={preparation.pending}
                  completePending={completion.pending}
                  actions={{
                    onPrepare: (lesson) => { setPreparationMinimized(false); preparation.onPrepare(lesson); },
                    onComplete: completion.onComplete,
                    onSelect: nav.selectLesson,
                    onPractice: (lessonId) => void afterSaving(() => { nav.setLessonId(lessonId); activateTab('workbench'); practiceView.openHome(); }),
                    onReview: openReview,
                    onOpenSources: () => selectTab('sources'),
                    onOpenNotebook: () => selectTab('notebook'),
                    onOpenQuiz: nav.openQuiz,
                    onApply: () => selectTab('workbench'),
                    onShowModuleTest: nav.showModuleTest,
                    onBuildProject: buildProject,
                  }}
                />
              )}
              {activeProgram && tab === 'plan' && <div className="mt-5"><PlanPanel programId={programId} onStartingPoint={() => selectTab('starting_point')} /></div>}
              {tab === 'portability' && <div className="mt-5"><PortabilityPanel programId={programId} onImported={handleImported} /></div>}
              {activeProgram && (tab === 'workbench' || practiceView.visited.size > 0) && (
                <div hidden={tab !== 'workbench'} className="mt-5">
                  <PracticeArea program={program} currentLesson={currentLesson} currentModule={currentModule} view={practiceView} />
                </div>
              )}
              {activeProgram && tab === 'quizzes' && (
                <div className="mt-4">
                  <QuizzesOverview
                    program={program}
                    formId={nav.quizFormId}
                    onFormIdChange={nav.setQuizFormId}
                    focusModuleId={nav.quizModuleFocus}
                    onOpenLesson={(lessonId) => {
                      const target = allLessons.find(({ lesson }) => lesson.id === lessonId);
                      if (target) void afterSaving(() => { nav.showLesson(target.module.id, lessonId); activateTab('lessons'); });
                    }}
                    completionFor={(lessonId) => {
                      const target = allLessons.find(({ lesson }) => lesson.id === lessonId)?.lesson;
                      return target ? { completed: target.completed, pending: completion.pending, onComplete: () => completion.onComplete(target) } : undefined;
                    }}
                  />
                </div>
              )}
              {tab === 'sources' && (
                <div className="mt-5 space-y-4">
                  <SourcesTab program={program} view={nav.sourcesView} onViewChange={nav.setSourcesView} onOpenReview={openHeldReview} />
                </div>
              )}
              {activeProgram && tab === 'tutor' && (
                <TutorPanel
                  program={program}
                  lesson={currentLesson}
                  onActiveChatChange={setTutorChatId}
                  expandStage={activeTutorStage}
                  onCycleExpand={() => setTutorExpandStage(cycleChatExpandStage)}
                />
              )}
              {activeProgram && tab === 'notebook' && <div className="mt-5"><NotebookPanel enabled program={program} lessonId={currentLesson?.id} {...memoryProps} drafts={notebookDrafts} /></div>}
              {activeProgram && nav.canvasOpened && tab === 'canvas' && (
                <div className="mt-5">
                  <Suspense fallback={<div role="status" className="rounded-xl border border-border bg-surface p-8 text-sm text-text-muted">Opening Canvas…</div>}>
                    <LazyCanvasPanel programId={programId} lessonId={currentLesson?.id} lessonTitle={currentLesson?.title ?? 'Learning canvas'} theme={theme} enabled lesson={currentLesson} />
                  </Suspense>
                </div>
              )}
              {activeProgram && tab === 'recall' && (
                <ProgramRecallTab
                  program={program}
                  currentLesson={currentLesson}
                  recallView={nav.recallView}
                  onRecallViewChange={nav.setRecallView}
                  {...memoryProps}
                />
              )}
              <InlineErrorBanner error={preparation.error ?? completion.error} visible={tab === 'lessons'} />
            </section>
          </main>

          <div className={wideTutor ? 'hidden' : undefined}>
            <CourseProvenance
              program={program}
              outlineGeneration={outlineGeneration}
              repair={repair}
              quizzes={quizzes}
              memory={memory}
              lessonsReady={readyCount}
              lessonsTotal={allLessons.length}
              saving={savingBeforeMove}
              onOpenSources={() => selectTab('sources')}
            />
          </div>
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
          paceMinutes={banner.paceMinutes}
          onOpenLesson={nav.openLesson}
          onReview={openReview}
        />
      )}
    </ProgramTangents>
  );
}
