import { useCallback, useEffect, useRef } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { AlertCircle, Check, Circle, Loader2 } from 'lucide-react';

import { invalidatePracticeSessions } from '@/features/learning/api/learningInvalidation';
import type * as Wire from '@/lib/bindings';

import { sameCodingBuildChoice, useCodingBuildStore } from './codingBuildStore';
import { SETTING_NAMES } from '../../session/practiceNames';

export interface CodingBuildChoice {
  lessonId?: string | null;
  form: Wire.Form;
  setting: Wire.Setting;
  language: string;
  difficulty: Wire.ProblemDifficulty;
  focus?: string | null;
  budgetSeconds?: number | null;
}

export interface CodingEntryProps {
  programId: string;
  choice: CodingBuildChoice;
  onReady: (sessionId: string) => void;
  onCancel: () => void;
}

const STEPS = ['Writing the problem', 'Proving it', 'Saving'] as const;

export function CodingEntry({ programId, choice, onReady, onCancel }: CodingEntryProps) {
  const queryClient = useQueryClient();
  const handle = useCodingBuildStore((store) => store.handles[programId]);
  const ensureBuild = useCodingBuildStore((store) => store.ensureBuild);
  const startSessionForBuild = useCodingBuildStore((store) => store.startSessionForBuild);
  const clearHandle = useCodingBuildStore((store) => store.clearHandle);

  const mountedRef = useRef(true);
  const latest = useRef({ choice, onReady });
  latest.current = { choice, onReady };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    void ensureBuild(programId, latest.current.choice);
  }, [ensureBuild, programId]);

  const launchSession = useCallback(async () => {
    const sessionId = await startSessionForBuild(programId);
    if (sessionId) {
      await invalidatePracticeSessions(queryClient, programId);
    }
  }, [programId, queryClient, startSessionForBuild]);

  const currentPhase = handle?.phase;
  const phaseKind = currentPhase?.kind;
  const readySessionId = currentPhase?.kind === 'ready' ? currentPhase.sessionId : null;
  const handleMatchesChoice = handle ? sameCodingBuildChoice(handle.choice, choice) : false;
  const activityId = handle?.activityId ?? null;
  useEffect(() => {
    if (phaseKind === 'ready' && readySessionId && handleMatchesChoice) {
      clearHandle(programId);
      latest.current.onReady(readySessionId);
    }
  }, [clearHandle, handleMatchesChoice, phaseKind, programId, readySessionId]);
  useEffect(() => {
    if (phaseKind === 'built' && activityId) {
      void launchSession();
    }
  }, [activityId, launchSession, phaseKind]);

  const retry = () => {
    if (handle?.phase.kind === 'failed' && handle.phase.stage === 'start' && handle.activityId) {
      void launchSession();
      return;
    }
    void ensureBuild(programId, handle?.choice ?? latest.current.choice, true);
  };

  const activeChoice = handle?.choice ?? choice;
  const phase = handle?.phase ?? { kind: 'building' as const };
  const step = handle?.step ?? 0;
  const failed = phase.kind === 'failed';
  const current = Math.min(step, STEPS.length);

  return (
    <main className="mx-auto flex w-full max-w-2xl flex-col gap-5 rounded-xl border border-border-subtle bg-surface p-6">
      <header className="flex flex-col gap-1">
        <p className="m-0 text-xxs font-semibold uppercase tracking-wider text-accent">
          Code · {SETTING_NAMES[activeChoice.setting]}
        </p>
        <h1 className="m-0 font-sans text-xl font-semibold tracking-tight text-text-primary">Building your problem</h1>
        <p className="m-0 text-sm text-text-secondary">
          It is checked before you see it, so the expected answers are right. You can leave: it keeps building.
        </p>
      </header>

      <div
        role="progressbar"
        aria-label="Building your problem"
        aria-valuemin={0}
        aria-valuemax={STEPS.length}
        aria-valuenow={current}
        aria-valuetext={`Step ${Math.min(current + 1, STEPS.length)} of ${STEPS.length}`}
        className="h-1.5 w-full overflow-hidden rounded-full bg-surface-sunken"
      >
        <div className="h-full rounded-full bg-accent transition-all" style={{ width: `${(current / STEPS.length) * 100}%` }} />
      </div>

      <ol className="m-0 flex list-none flex-col gap-2.5 p-0">
        {STEPS.map((name, index) => {
          const done = index < current;
          const active = index === current && !failed;
          return (
            <li key={name} className="flex items-center gap-2.5 text-sm text-text-primary">
              {done ? (
                <Check className="h-4 w-4 text-success-fg" aria-hidden="true" />
              ) : active ? (
                <Loader2 className="h-4 w-4 animate-spin text-accent" aria-hidden="true" />
              ) : (
                <Circle className="h-4 w-4 text-text-tertiary" aria-hidden="true" />
              )}
              <span>{name}</span>
              <span className="text-xs text-text-secondary">{done ? 'Done' : active ? 'Working' : 'Waiting'}</span>
            </li>
          );
        })}
      </ol>

      {phase.kind === 'starting' || phase.kind === 'built' ? (
        <p role="status" className="m-0 text-xs text-text-secondary">
          Opening your session…
        </p>
      ) : null}
      {phase.kind === 'failed' ? (
        <div role="alert" className="flex flex-wrap items-center gap-3 rounded-lg border border-danger/30 bg-danger-muted px-3 py-2 text-xs text-danger-fg">
          <AlertCircle className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span>{phase.message}</span>
          <button
            type="button"
            onClick={retry}
            className="inline-flex h-7 cursor-pointer items-center rounded-md border border-border-default bg-surface px-2.5 text-xs font-medium text-text-primary shadow-control hover:bg-surface-raised"
          >
            Try again
          </button>
        </div>
      ) : null}

      <div>
        <button
          type="button"
          onClick={onCancel}
          className="inline-flex h-8 cursor-pointer items-center rounded-lg border border-border-default bg-surface px-3.5 text-xs font-medium text-text-secondary shadow-control hover:border-border-strong hover:bg-surface-raised hover:text-text-primary"
        >
          Cancel
        </button>
      </div>
    </main>
  );
}
