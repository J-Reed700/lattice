import { useCallback, useEffect, useRef, useState } from 'react';

import type { ProgramRecallView } from '@/features/learning/curriculum/ProgramRecallTab';
import { WORKSPACE_PANEL_ID, type SourcesView, type WorkspaceTab } from '@/features/learning/curriculum/workspaceTabModel';
import { usePracticeView } from '@/features/learning/practice/home/usePracticeView';
import type { LearningModuleDto, LearningProgramDto } from '@/lib/bindings';
import { flushPendingSaves } from '@/lib/pendingSaves';
import type { StudyDestination, StudyTab } from '@/lib/studyActivity';

const isDraftTab = (next: WorkspaceTab) => next === 'lessons' || next === 'sources' || next === 'portability';

/**
 * Where the learner is in a course workspace: the tab, the module and lesson,
 * and what is open inside the tabs. A move first lets the pending saves finish,
 * and does not happen if one fails.
 */
export function useWorkspaceNavigation(program: LearningProgramDto, destination: StudyDestination | undefined) {
  const activeProgram = program.summary.status === 'active';
  const [moduleId, setModuleId] = useState(() => program.modules.find((m) => m.lessons.some((l) => l.id === program.summary.currentLessonId))?.id ?? program.modules[0]?.id ?? '');
  const [lessonId, setLessonId] = useState(program.summary.currentLessonId ?? program.modules[0]?.lessons[0]?.id ?? '');
  const [tab, setTab] = useState<WorkspaceTab>('lessons');
  const [canvasOpened, setCanvasOpened] = useState(false);
  // The quiz open in the Quizzes tab (runner or result), and a module test row to bring into view.
  const [quizFormId, setQuizFormId] = useState<string | null>(null);
  const [quizModuleFocus, setQuizModuleFocus] = useState<string | null>(null);
  const [recallView, setRecallView] = useState<ProgramRecallView>('lesson');
  const [sourcesView, setSourcesView] = useState<SourcesView>('library');
  const [savingBeforeMove, setSavingBeforeMove] = useState(false);
  const practiceView = usePracticeView({ kind: 'home' });

  const open = useCallback((next: StudyTab) => {
    const resolved: WorkspaceTab = next === 'study' ? 'lessons' : next === 'practical' || next === 'drills' ? 'workbench' : next;
    if (!activeProgram && !isDraftTab(resolved)) {
      setTab('lessons');
      return;
    }
    if (next === 'canvas') setCanvasOpened(true);
    if (next === 'practical') practiceView.openActivity();
    if (next === 'drills') practiceView.resumeDrill();
    setTab(resolved);
  }, [activeProgram, practiceView]);

  useEffect(() => {
    if (!activeProgram && !isDraftTab(tab)) setTab('lessons');
  }, [activeProgram, tab]);

  const openedDestination = useRef<StudyDestination | undefined>(undefined);
  useEffect(() => {
    if (!destination?.tab || openedDestination.current === destination) return;
    openedDestination.current = destination;
    const targetModule = program.modules.find((module) => destination.lessonId ? module.lessons.some((lesson) => lesson.id === destination.lessonId) : module.id === destination.moduleId);
    if (targetModule) {
      setModuleId(targetModule.id);
      setLessonId(destination.lessonId ?? targetModule.lessons[0]?.id ?? '');
    }
    if (destination.formId) setQuizFormId(destination.formId);
    if (destination.tab === 'quizzes' && !destination.formId) setQuizModuleFocus(destination.lessonId ? null : destination.moduleId ?? null);
    if (activeProgram && destination.recallView) setRecallView(destination.recallView);
    if (activeProgram && destination.attemptMode) practiceView.openAttempt(destination.attemptMode);
    open(destination.tab);
  }, [activeProgram, destination, program.modules, open, practiceView]);

  /** Runs `move` once the pending saves have finished; false when it did not run. */
  const afterSaving = async (move: () => void) => {
    if (savingBeforeMove) return false;
    setSavingBeforeMove(true);
    let saved = false;
    try {
      saved = await flushPendingSaves();
    } finally {
      setSavingBeforeMove(false);
    }
    if (!saved) return false;
    move();
    return true;
  };

  const selectTab = (next: WorkspaceTab) => {
    void afterSaving(() => open(next));
  };
  /** A tab behind the More menu: the panel takes focus, as the menu that chose it has closed. */
  const selectMoreTab = (next: WorkspaceTab) => {
    void afterSaving(() => {
      open(next);
      document.getElementById(WORKSPACE_PANEL_ID)?.focus();
    });
  };
  const selectLesson = (selectedLessonId: string) => afterSaving(() => setLessonId(selectedLessonId));
  const openModule = (module: LearningModuleDto) => void afterSaving(() => {
    setModuleId(module.id);
    setLessonId(module.lessons.find((lesson) => !lesson.completed)?.id ?? module.lessons[0]?.id ?? '');
    setTab('lessons');
  });
  const openLesson = (module: LearningModuleDto, selectedLessonId: string) => void afterSaving(() => {
    setModuleId(module.id);
    setLessonId(selectedLessonId);
    setTab('lessons');
    requestAnimationFrame(() => document.getElementById(`lesson-${selectedLessonId}`)?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
  });
  /** Selects a lesson with its module, in the tab the learner is on. */
  const showLesson = (targetModuleId: string, targetLessonId: string) => {
    setModuleId(targetModuleId);
    setLessonId(targetLessonId);
  };
  const openQuiz = (formId: string) => void afterSaving(() => { setQuizFormId(formId); open('quizzes'); });
  const showModuleTest = (testModuleId: string) => void afterSaving(() => { setQuizFormId(null); setQuizModuleFocus(testModuleId); open('quizzes'); });
  /** After an import replaced the course's work: what was open in the tabs is discarded. */
  const discardOpenViews = useCallback(() => {
    practiceView.reset();
    setCanvasOpened(false);
    setQuizFormId(null);
  }, [practiceView]);

  return {
    tab,
    moduleId,
    lessonId,
    canvasOpened,
    quizFormId,
    quizModuleFocus,
    recallView,
    sourcesView,
    savingBeforeMove,
    practiceView,
    setLessonId,
    setQuizFormId,
    setRecallView,
    setSourcesView,
    afterSaving,
    activateTab: open,
    selectTab,
    selectMoreTab,
    selectLesson,
    openModule,
    openLesson,
    showLesson,
    openQuiz,
    showModuleTest,
    discardOpenViews,
  };
}
