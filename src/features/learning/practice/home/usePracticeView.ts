import { useCallback, useMemo, useState } from 'react';

import type { CodingBuildChoice } from '@/features/learning/practice/kinds';
import type { ComposerRequest } from '@/features/learning/practice/practical/PracticalWorkbenchPanel';

export type AttemptMode = 'practice' | 'feynman';

/** A written attempt to reopen, in the lesson it was made on. */
export interface AttemptRef {
  sessionId: string;
  lessonId: string;
}

/** A review drill open request: a new nonce distinguishes explicit re-opens from retained tab switches. */
export interface DrillOpenState {
  attemptId: string | null;
  nonce: number;
}

/** What the retained practical workbench was last opened on. */
export interface ActivityOpenState {
  activityId: string | null;
  composer: ComposerRequest | null;
  /** `undefined` means default (current lesson); `null` means course-level; string means a specific lesson. */
  lessonId?: string | null;
}

export type PracticeView =
  | { kind: 'home' }
  | { kind: 'coding-build'; choice: CodingBuildChoice }
  | { kind: 'coding'; sessionId: string }
  | { kind: 'attempt'; mode: AttemptMode; attempt: AttemptRef | null }
  | { kind: 'drill'; attemptId: string | null }
  | { kind: 'activity'; activityId: string | null; composer: ComposerRequest | null; lessonId?: string | null };

/** Views whose screens stay mounted, hidden, once opened, so their work is still there on return. */
export type RetainedKind = 'attempt' | 'drill' | 'activity';

export interface PracticeViewState {
  view: PracticeView;
  visited: ReadonlySet<RetainedKind>;
  /** What each retained screen was last opened on. */
  attemptMode: AttemptMode;
  attempt: AttemptRef | null;
  drillAttemptId: string | null;
  drillOpen: DrillOpenState;
  activity: ActivityOpenState;
  activityOpenNonce: number;
  isHome: boolean;
  openHome: () => void;
  openCodingBuild: (choice: CodingBuildChoice) => void;
  openCoding: (sessionId: string) => void;
  openAttempt: (mode?: AttemptMode, attempt?: AttemptRef | null) => void;
  openDrill: (attemptId?: string | null) => void;
  resumeDrill: () => void;
  openActivity: (activityId?: string | null, composer?: ComposerRequest | null, lessonId?: string | null) => void;
  resumeActivity: () => void;
  /** Home, and every retained screen discarded (after an import replaced the course's work). */
  reset: () => void;
}

interface State {
  view: PracticeView;
  visited: ReadonlySet<RetainedKind>;
  attemptMode: AttemptMode;
  attempt: AttemptRef | null;
  drill: DrillOpenState;
  activity: ActivityOpenState;
  activityOpenNonce: number;
}

const NO_ACTIVITY: ActivityOpenState = { activityId: null, composer: null };
const NO_DRILL: DrillOpenState = { attemptId: null, nonce: 0 };

function retained(view: PracticeView): RetainedKind | null {
  return view.kind === 'attempt' || view.kind === 'drill' || view.kind === 'activity' ? view.kind : null;
}

function activityStateOf(view: Extract<PracticeView, { kind: 'activity' }>): ActivityOpenState {
  return view.lessonId !== undefined
    ? { activityId: view.activityId, composer: view.composer, lessonId: view.lessonId }
    : { activityId: view.activityId, composer: view.composer };
}

function stateOf(view: PracticeView, previous: State | null, bumpNonce = true): State {
  const kind = retained(view);
  const visited = previous ? new Set(previous.visited) : new Set<RetainedKind>();
  if (kind) visited.add(kind);
  const previousDrill = previous?.drill ?? NO_DRILL;
  const drill = view.kind === 'drill'
    ? { attemptId: view.attemptId, nonce: bumpNonce ? previousDrill.nonce + 1 : previousDrill.nonce }
    : previousDrill;
  const previousActivityNonce = previous?.activityOpenNonce ?? 0;
  const activityOpenNonce = view.kind === 'activity' && bumpNonce ? previousActivityNonce + 1 : previousActivityNonce;
  return {
    view,
    visited,
    attemptMode: view.kind === 'attempt' ? view.mode : (previous?.attemptMode ?? 'practice'),
    attempt: view.kind === 'attempt' ? view.attempt : (previous?.attempt ?? null),
    drill,
    activity: view.kind === 'activity' ? activityStateOf(view) : (previous?.activity ?? NO_ACTIVITY),
    activityOpenNonce,
  };
}

/** Which screen of the Practice area is open. */
export function usePracticeView(initial: PracticeView = { kind: 'home' }): PracticeViewState {
  const [state, setState] = useState<State>(() => stateOf(initial, null));

  const show = useCallback((view: PracticeView) => setState((current) => stateOf(view, current)), []);

  const openHome = useCallback(() => show({ kind: 'home' }), [show]);
  const openCodingBuild = useCallback((choice: CodingBuildChoice) => show({ kind: 'coding-build', choice }), [show]);
  const openCoding = useCallback((sessionId: string) => show({ kind: 'coding', sessionId }), [show]);
  const openAttempt = useCallback(
    (mode: AttemptMode = 'practice', attempt: AttemptRef | null = null) => show({ kind: 'attempt', mode, attempt }),
    [show],
  );
  const openDrill = useCallback((attemptId: string | null = null) => show({ kind: 'drill', attemptId }), [show]);
  const resumeDrill = useCallback(
    () => setState((current) => stateOf({ kind: 'drill', attemptId: current.drill.attemptId }, current, false)),
    [],
  );
  const openActivity = useCallback(
    (activityId: string | null = null, composer: ComposerRequest | null = null, lessonId?: string | null) =>
      show(lessonId !== undefined ? { kind: 'activity', activityId, composer, lessonId } : { kind: 'activity', activityId, composer }),
    [show],
  );
  const resumeActivity = useCallback(
    () =>
      setState((current) =>
        stateOf(
          current.activity.lessonId !== undefined
            ? { kind: 'activity', activityId: current.activity.activityId, composer: null, lessonId: current.activity.lessonId }
            : { kind: 'activity', activityId: current.activity.activityId, composer: null },
          current,
          false,
        ),
      ),
    [],
  );
  const reset = useCallback(() => setState(stateOf({ kind: 'home' }, null)), []);

  return useMemo(
    () => ({
      view: state.view,
      visited: state.visited,
      attemptMode: state.attemptMode,
      attempt: state.attempt,
      drillAttemptId: state.drill.attemptId,
      drillOpen: state.drill,
      activity: state.activity,
      activityOpenNonce: state.activityOpenNonce,
      isHome: state.view.kind === 'home',
      openHome,
      openCodingBuild,
      openCoding,
      openAttempt,
      openDrill,
      resumeDrill,
      openActivity,
      resumeActivity,
      reset,
    }),
    [state, openHome, openCodingBuild, openCoding, openAttempt, openDrill, resumeDrill, openActivity, resumeActivity, reset],
  );
}
