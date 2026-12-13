import { useEffect, useRef } from 'react';

import { ArrowLeft } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { DrillBuilding } from './DrillBuilding';
import { DrillChoose } from './DrillChoose';
import { DrillFailure } from './DrillFailure';
import { DrillGrading } from './DrillGrading';
import { drillMeta } from './drillMaterial';
import { DrillReview } from './DrillReview';
import { DrillReveal } from './reveal/DrillReveal';
import { useCodeReviewDrill } from './useCodeReviewDrill';

/** A course's review drills, from the choice of a lesson to the reveal of what was planted in it. */
export function CourseDrillsPanel({ programId, attemptId = null }: { programId: string; attemptId?: string | null }) {
  const drill = useCodeReviewDrill(programId);
  const opened = useRef<string | null>(null);
  useEffect(() => {
    if (attemptId && attemptId !== opened.current) {
      opened.current = attemptId;
      drill.restore(attemptId);
    }
  }, [attemptId, drill]);
  const { stage, failure, result, session } = drill;
  const back = (
    <Button type="button" variant="outline" size="sm" className="h-8 gap-1.5" onClick={drill.toChoices}>
      <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
      Back to drill setup
    </Button>
  );

  if ((stage === 'reviewing' || stage === 'submitting') && session) {
    return (
      <div className="h-[calc(100dvh-15rem)] min-h-[30rem] overflow-hidden rounded-xl border border-border-subtle bg-surface">
        <DrillReview drill={drill} back={back} />
      </div>
    );
  }

  let content;
  if (stage === 'choose') {
    content = (
      <DrillChoose
        programId={programId}
        options={drill.options}
        onChange={drill.setOptions}
        onStart={(patch) => drill.start(patch)}
        onOpenAttempt={drill.restore}
      />
    );
  } else if (stage === 'starting') {
    content = failure
      ? (
        <DrillFailure failure={failure} onRetry={drill.retry}>
          <Button type="button" variant="ghost" size="sm" onClick={drill.toChoices}>Back to the choices</Button>
        </DrillFailure>
      )
      : <DrillBuilding building={drill.building} onStop={drill.stopWaiting} />;
  } else if (stage === 'loading' || !result) {
    content = failure
      ? (
        <DrillFailure failure={failure} onRetry={drill.retry}>
          <Button type="button" variant="ghost" size="sm" onClick={drill.toChoices}>Start a new drill</Button>
        </DrillFailure>
      )
      : <p role="status" className="text-sm text-text-secondary">Opening your review…</p>;
  } else if (stage === 'grading') {
    content = (
      <>
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 className="font-sans text-xl font-semibold tracking-tight text-text-primary">{result.drill.title}</h2>
            <p className="mt-1 text-xs text-text-secondary">{drillMeta(result.drill, result.mode)}</p>
          </div>
          {back}
        </div>
        {failure && <div className="my-4"><DrillFailure failure={failure} onRetry={drill.retry} /></div>}
        <div className="mt-4">
          <DrillGrading result={result} message={drill.gradingMessage} regrading={drill.regrading} onRegrade={drill.regrade} />
        </div>
      </>
    );
  } else {
    content = (
      <>
        {failure && <div className="mb-4"><DrillFailure failure={failure} onRetry={drill.retry} /></div>}
        <DrillReveal result={result} onNextDrill={drill.nextDrill} onRegrade={drill.regrade} regrading={drill.regrading} />
      </>
    );
  }

  return (
    <div className={cn('pb-8', stage === 'revealed' ? 'max-w-6xl' : 'max-w-[800px]')}>
      {stage !== 'choose' && stage !== 'grading' && <div className="mb-3 flex items-center justify-end">{back}</div>}
      {content}
    </div>
  );
}
