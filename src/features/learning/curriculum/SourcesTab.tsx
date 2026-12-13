import type { SourcesView } from '@/features/learning/curriculum/workspaceTabModel';
import { SourceMaintenancePanel } from '@/features/learning/sources/SourceMaintenancePanel';
import { SourcesPanel } from '@/features/learning/sources/SourcesPanel';
import type { LearningProgramDto } from '@/lib/bindings';

const VIEWS: readonly { id: SourcesView; label: string }[] = [
  { id: 'library', label: 'Source library' },
  { id: 'maintenance', label: 'Reconnect quotes & versions' },
];

/** The course's sources: its library and the upkeep of quotes, once the course is accepted. */
export function SourcesTab({ program, view, onViewChange, onOpenReview }: {
  program: LearningProgramDto;
  view: SourcesView;
  onViewChange: (view: SourcesView) => void;
  onOpenReview: () => void;
}) {
  if (program.summary.status !== 'active') {
    return (
      <div className="rounded-xl border border-dashed border-border-default bg-bg p-6">
        <h3 className="font-sans text-lg font-semibold tracking-tight text-text-primary">Accept this outline to open its source library</h3>
        <p className="mt-2 max-w-2xl text-sm leading-6 text-text-secondary">The outline’s original material is shown in each citation. After acceptance, you can add program-scoped snapshots, read saved versions, search their text, and review changes here.</p>
      </div>
    );
  }
  return (
    <>
      <div role="group" aria-label="Sources view" className="inline-flex flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-1 text-xs">
        {VIEWS.map((option) => (
          <button
            key={option.id}
            type="button"
            aria-pressed={view === option.id}
            onClick={() => onViewChange(option.id)}
            className={`inline-flex h-7 items-center rounded-md px-3 text-xs font-medium transition-colors ${
              view === option.id ? 'bg-surface text-text-primary shadow-2xs' : 'text-text-secondary hover:text-text-primary'
            }`}
          >
            {option.label}
          </button>
        ))}
      </div>
      {view === 'library'
        ? <SourcesPanel programId={program.summary.id} onOpenReview={onOpenReview} />
        : <SourceMaintenancePanel key={program.summary.id} programId={program.summary.id} />}
    </>
  );
}
