import type { LearningModuleDto, LearningProgramDto } from '@/lib/bindings';

/** Whether the module closes the course, so its project brings the whole course together. */
export function isFinalModule(program: LearningProgramDto, module: LearningModuleDto): boolean {
  return module.id === program.modules.at(-1)?.id;
}

/** The brief of a project shaped by what a module teaches: the whole course's, for the module that closes it. */
export function moduleProjectBrief(program: LearningProgramDto, module: LearningModuleDto): string {
  const finalModule = isFinalModule(program, module);
  const scope = finalModule ? program.modules : [module];
  const progression = scope
    .map((item) => (item.project
      ? `${item.project.title}: ${item.project.brief} Deliverables: ${item.project.deliverables.join('; ')}. Success criteria: ${item.project.successCriteria.join('; ')}`
      : item.summary))
    .join(' | ');
  const outcomes = scope.flatMap((item) => item.outcomes).join('; ');
  const lessons = scope.flatMap((item) => item.lessons.map((lesson) => lesson.title)).join('; ');
  return `Create a ${finalModule ? 'final capstone integrating the complete course' : 'module project'} for ${program.summary.goal}. Project progression: ${progression}. Each milestone must extend the same project artifact and include a revision after feedback. Outcomes: ${outcomes}. Require a concrete artifact, milestones, constraints, an explicit grading rubric, and a reflection on tradeoffs. Build on these lessons: ${lessons}.`;
}
