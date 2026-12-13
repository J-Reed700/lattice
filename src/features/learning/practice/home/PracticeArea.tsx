import { useCallback, useId, useRef, useState, type KeyboardEvent } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft } from 'lucide-react';

import { invalidatePracticeSessions } from '@/features/learning/api/learningInvalidation';
import { CourseDrillsPanel } from '@/features/learning/drills/CourseDrillsPanel';
import { FeynmanTechniquePanel } from '@/features/learning/practice/FeynmanTechniquePanel';
import { CodingEntry, kinds, type CodingBuildChoice } from '@/features/learning/practice/kinds';
import { isCodingBuildActive, sameCodingBuildChoice, useCodingBuildStore } from '@/features/learning/practice/kinds/program/codingBuildStore';
import { PracticalWorkbenchPanel } from '@/features/learning/practice/practical/PracticalWorkbenchPanel';
import { PracticeWorkbenchPanel } from '@/features/learning/practice/PracticeWorkbenchPanel';
import { PracticeSession } from '@/features/learning/practice/session/PracticeSession';
import { StatusLine } from '@/features/learning/practice/shared/StatusLine';
import type * as Wire from '@/lib/bindings';
import { getErrorMessage } from '@/lib/errorUtils';

import { CODING_LANGUAGE, MOCK_DIFFICULTY, type StartAction } from './practiceChoices';
import { PracticeHome } from './PracticeHome';
import { practiceHomeApi } from './practiceHomeApi';

import type { HistoryTarget } from './historyItems';
import type { PracticeViewState } from './usePracticeView';

export interface PracticeAreaProps {
  program: Wire.LearningProgramDto;
  currentLesson: Wire.LearningLessonDto | undefined;
  currentModule: Wire.LearningModuleDto | undefined;
  view: PracticeViewState;
}

const SUB_TABS = [
  { id: 'attempt', label: 'Written practice' },
  { id: 'activity', label: 'Code & simulations' },
  { id: 'drill', label: 'Review drills' },
] as const;

type SubTabId = (typeof SUB_TABS)[number]['id'];

/** The one Practice page and the screens it opens, with the work in each kept when the learner returns to the page. */
export function PracticeArea({ program, currentLesson, currentModule, view }: PracticeAreaProps) {
  const programId = program.summary.id;
  const client = useQueryClient();
  const uid = useId();
  const tabRefs = useRef<Partial<Record<SubTabId, HTMLButtonElement | null>>>({});
  const [startError, setStartError] = useState<string | null>(null);
  const kind = view.view.kind;
  const subView = kind === 'attempt' || kind === 'activity' || kind === 'drill';
  const codingBuild = useCodingBuildStore((store) => store.handles[programId]);
  const clearCodingBuild = useCodingBuildStore((store) => store.clearHandle);
  const discardCodingBuild = useCodingBuildStore((store) => store.discardBuild);

  const openOrReattachCodingBuild = useCallback(
    (choice: CodingBuildChoice) => {
      if (
        (isCodingBuildActive(codingBuild) || codingBuild?.phase.kind === 'built') &&
        codingBuild &&
        sameCodingBuildChoice(codingBuild.choice, choice)
      ) {
        view.openCodingBuild(codingBuild.choice);
        return;
      }
      if (codingBuild) {
        if (isCodingBuildActive(codingBuild)) {
          discardCodingBuild(programId);
        } else {
          clearCodingBuild(programId);
        }
      }
      view.openCodingBuild(choice);
    },
    [clearCodingBuild, codingBuild, discardCodingBuild, programId, view],
  );

  const start = useCallback(
    (action: StartAction) => {
      setStartError(null);
      if (action.kind === 'coding-build') openOrReattachCodingBuild(action.choice);
      else if (action.kind === 'activity') view.openActivity(null, action.composer);
      else if (action.kind === 'attempt') view.openAttempt(action.mode);
      else view.openDrill();
    },
    [openOrReattachCodingBuild, view],
  );

  const openTarget = useCallback(
    (target: HistoryTarget) => {
      setStartError(null);
      switch (target.kind) {
        case 'coding':
          view.openCoding(target.sessionId);
          break;
        case 'coding-activity':
          practiceHomeApi
            .startPracticeSession(programId, target.activityId)
            .then(async (sessionId) => {
              view.openCoding(sessionId);
              await invalidatePracticeSessions(client, programId);
            })
            .catch((error: unknown) => setStartError(getErrorMessage(error)));
          break;
        case 'activity':
          view.openActivity(target.activityId, null, target.lessonId);
          break;
        case 'attempt':
          view.openAttempt(target.mode, { sessionId: target.sessionId, lessonId: target.lessonId });
          break;
        case 'drill':
          view.openDrill(target.attemptId);
          break;
      }
    },
    [client, programId, view],
  );

  const startDue = useCallback(
    (item: Wire.DueItemDto) => {
      if (item.kind === 'coding_patterns') {
        openOrReattachCodingBuild({
          lessonId: item.lessonId ?? currentLesson?.id ?? null,
          form: 'build',
          setting: 'coached',
          language: CODING_LANGUAGE,
          difficulty: 'easy',
        });
      } else {
        view.openDrill();
      }
    },
    [currentLesson?.id, openOrReattachCodingBuild, view],
  );

  const tryInterview = useCallback(
    (setting: Wire.Setting) => {
      openOrReattachCodingBuild({
        lessonId: currentLesson?.id ?? null,
        form: 'build',
        setting,
        language: CODING_LANGUAGE,
        difficulty: MOCK_DIFFICULTY,
      });
    },
    [currentLesson?.id, openOrReattachCodingBuild],
  );

  const openSubTab = (id: SubTabId) => {
    if (id === 'attempt') view.openAttempt(view.attemptMode, view.attempt);
    else if (id === 'drill') view.resumeDrill();
    else view.resumeActivity();
  };

  const onTabKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const index = SUB_TABS.findIndex((tab) => tab.id === kind);
    const last = SUB_TABS.length - 1;
    const next =
      event.key === 'ArrowRight' ? (index + 1) % SUB_TABS.length
      : event.key === 'ArrowLeft' ? (index + last) % SUB_TABS.length
      : event.key === 'Home' ? 0
      : event.key === 'End' ? last
      : null;
    if (next === null) return;
    event.preventDefault();
    const target = SUB_TABS[next]!.id;
    openSubTab(target);
    tabRefs.current[target]?.focus();
  };

  const tabId = (id: SubTabId) => `${uid}-tab-${id}`;
  const panelId = (id: SubTabId) => `${uid}-panel-${id}`;
  const attemptLesson = view.attempt
    ? (program.modules.flatMap((module) => module.lessons).find((lesson) => lesson.id === view.attempt?.lessonId) ?? currentLesson)
    : currentLesson;
  const activityLesson = view.activity.lessonId === undefined
    ? (currentLesson ?? null)
    : view.activity.lessonId === null
      ? null
      : (program.modules.flatMap((module) => module.lessons).find((lesson) => lesson.id === view.activity.lessonId) ?? null);

  return (
    <div className="space-y-4">
      {kind !== 'home' && (
        <div className="flex flex-wrap items-center gap-2.5">
          <button
            type="button"
            onClick={view.openHome}
            className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-border-default bg-surface px-2.5 text-xs font-medium text-text-secondary shadow-control hover:border-border-strong hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Back to Practice</span>
          </button>
          {subView && (
            <div role="tablist" aria-label="Practice activities" onKeyDown={onTabKeyDown} className="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-0.5">
              {SUB_TABS.map((tab) => (
                <button
                  key={tab.id}
                  ref={(node) => {
                    tabRefs.current[tab.id] = node;
                  }}
                  id={tabId(tab.id)}
                  type="button"
                  role="tab"
                  aria-selected={kind === tab.id}
                  aria-controls={panelId(tab.id)}
                  tabIndex={kind === tab.id ? 0 : -1}
                  onClick={() => openSubTab(tab.id)}
                  className={`inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
                    kind === tab.id ? 'bg-surface text-text-primary shadow-control' : 'text-text-secondary hover:text-text-primary'
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          )}
          {kind === 'attempt' && view.visited.has('attempt') && (
            <div role="group" aria-label="Written practice mode" className="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-0.5 lg:ml-auto">
              {(['practice', 'feynman'] as const).map((mode) => (
                <button
                  key={mode}
                  type="button"
                  aria-pressed={view.attemptMode === mode}
                  onClick={() => view.openAttempt(mode, view.attempt)}
                  className={`inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
                    view.attemptMode === mode ? 'bg-surface text-text-primary shadow-control' : 'text-text-secondary hover:text-text-primary'
                  }`}
                >
                  {mode === 'practice' ? 'Grounded practice' : 'Feynman technique (Teach a beginner)'}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {startError && <StatusLine state={{ kind: 'error', message: startError }} />}

      {view.view.kind === 'home' && (
        <PracticeHome
          programId={programId}
          goal={program.summary.goal}
          lessonId={currentLesson?.id ?? null}
          onStart={start}
          onOpenTarget={openTarget}
          onStartDue={startDue}
          onOpenWorkbench={() => view.openActivity()}
          onResumeBuild={view.openCodingBuild}
        />
      )}

      {view.view.kind === 'coding-build' && (
        <CodingEntry
          programId={programId}
          choice={view.view.choice}
          onReady={view.openCoding}
          onCancel={() => {
            discardCodingBuild(programId);
            view.openHome();
          }}
        />
      )}
      {view.view.kind === 'coding' && (
        <PracticeSession key={view.view.sessionId} programId={programId} sessionId={view.view.sessionId} kinds={kinds} onExit={view.openHome} onTryInterview={tryInterview} />
      )}

      <div role="tabpanel" id={panelId('attempt')} aria-labelledby={tabId('attempt')} hidden={kind !== 'attempt'} className="space-y-4">
        {view.visited.has('attempt') && (
          <>
            <div hidden={view.attemptMode !== 'practice'}>
              <PracticeWorkbenchPanel
                key={`${attemptLesson?.id ?? ''}:${view.attempt?.sessionId ?? ''}`}
                program={program}
                lesson={attemptLesson}
                attemptId={view.attempt?.sessionId ?? null}
              />
            </div>
            {view.attemptMode === 'feynman' && <FeynmanTechniquePanel program={program} lesson={currentLesson} module={currentModule} />}
          </>
        )}
      </div>
      <div role="tabpanel" id={panelId('activity')} aria-labelledby={tabId('activity')} hidden={kind !== 'activity'}>
        {view.visited.has('activity') && (
          <PracticalWorkbenchPanel
            program={program}
            lesson={activityLesson}
            activityId={view.activity.activityId}
            openNonce={view.activityOpenNonce}
            composer={view.activity.composer}
          />
        )}
      </div>
      <div role="tabpanel" id={panelId('drill')} aria-labelledby={tabId('drill')} hidden={kind !== 'drill'}>
        {view.visited.has('drill') && (
          <CourseDrillsPanel
            programId={programId}
            attemptId={view.drillOpen.attemptId}
            openNonce={view.drillOpen.nonce}
          />
        )}
      </div>
    </div>
  );
}
