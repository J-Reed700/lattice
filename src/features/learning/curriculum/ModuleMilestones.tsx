import { isFinalModule } from '@/features/learning/curriculum/moduleProject';
import { ModuleTestCallout } from '@/features/learning/quizzes/ModuleTestCallout';
import type { LearningModuleDto, LearningProgramDto } from '@/lib/bindings';

const MILESTONE_NUMBER = 'mr-1.5 text-xs font-semibold tabular-nums text-accent';
const MILESTONE_BUTTON = 'inline-flex h-8 items-center rounded-lg px-2.5 text-left text-xs font-medium text-text-secondary transition-colors hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50';

/** What follows the lessons of a module: applying them, its test, and a project built from them. */
export function ModuleMilestones({ program, module, onApply, onOpenQuiz, onShowModuleTest, onBuildProject }: {
  program: LearningProgramDto;
  module: LearningModuleDto | undefined;
  onApply: () => void;
  onOpenQuiz: (formId: string) => void;
  onShowModuleTest: (moduleId: string) => void;
  onBuildProject: (module: LearningModuleDto) => void;
}) {
  const completed = module?.lessons.filter((item) => item.completed).length ?? 0;
  const total = module?.lessons.length ?? 0;
  return (
    <nav aria-label="Module milestones" className="studio-milestones flex flex-wrap items-center gap-1 text-xs">
      <span className="inline-flex h-8 items-center px-2.5 text-xs text-text-secondary"><span className={MILESTONE_NUMBER}>01</span>Learn · {completed} of {total} complete</span>
      <button type="button" onClick={onApply} className={MILESTONE_BUTTON}><span className={MILESTONE_NUMBER}>02</span>Apply →</button>
      {module && <ModuleTestCallout program={program} module={module} onOpenForm={onOpenQuiz} onShowTest={() => onShowModuleTest(module.id)} />}
      <button
        type="button"
        disabled={!module?.lessons.some((item) => item.preparation === 'ready')}
        onClick={() => { if (module) onBuildProject(module); }}
        title="A project brief shaped by these outcomes, with deliverables and a rubric."
        className={MILESTONE_BUTTON}
      >
        <span className={MILESTONE_NUMBER}>04</span>{module && isFinalModule(program, module) ? 'Build your capstone →' : 'Build a module project →'}
      </button>
    </nav>
  );
}
