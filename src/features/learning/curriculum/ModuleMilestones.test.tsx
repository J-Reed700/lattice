import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { ModuleMilestones } from '@/features/learning/curriculum/ModuleMilestones';
import type { LearningLessonDto, LearningModuleDto, LearningProgramDto } from '@/lib/bindings';

// The module test's own status is tested with it; here it only shows it was given the module.
vi.mock('@/features/learning/quizzes/ModuleTestCallout', () => ({
  ModuleTestCallout: ({ module, onShowTest }: { module: LearningModuleDto; onShowTest: () => void }) => (
    <button type="button" onClick={onShowTest}>{`Test of ${module.title}`}</button>
  ),
}));

const lesson = (id: string, overrides: Partial<LearningLessonDto> = {}) =>
  ({ id, title: id, completed: false, preparation: 'outline', ...overrides }) as unknown as LearningLessonDto;
const module = (id: string, lessons: LearningLessonDto[]): LearningModuleDto => ({ id, title: id, summary: '', outcomes: [], lessons });

const reading = module('Reading a tide table', [lesson('a', { completed: true, preparation: 'ready' }), lesson('b')]);
const spring = module('Spring and neap tides', [lesson('c', { preparation: 'ready' })]);
const course = { summary: { goal: 'Plan a day on the water' }, modules: [reading, spring] } as unknown as LearningProgramDto;

function show(target: LearningModuleDto | undefined) {
  const handlers = { onApply: vi.fn(), onOpenQuiz: vi.fn(), onShowModuleTest: vi.fn(), onBuildProject: vi.fn() };
  render(<ModuleMilestones program={course} module={target} {...handlers} />);
  return handlers;
}

describe('ModuleMilestones', () => {
  it('counts the lessons of the module that are complete', () => {
    show(reading);
    expect(screen.getByRole('navigation', { name: 'Module milestones' })).toHaveTextContent('Learn · 1 of 2 complete');
  });

  it('hands over the module whose project is to be built', async () => {
    const user = userEvent.setup();
    const first = show(reading);
    expect(screen.getByRole('button', { name: /Build a module project/ })).toBeEnabled();
    await user.click(screen.getByRole('button', { name: /Build a module project/ }));
    expect(first.onBuildProject).toHaveBeenCalledWith(reading);
  });

  it('calls the last module\'s project the capstone', () => {
    show(spring);
    expect(screen.getByRole('button', { name: /Build your capstone/ })).toBeEnabled();
  });

  it('offers no project while no lesson of the module is prepared', () => {
    show(module('Unwritten', [lesson('d')]));
    expect(screen.getByRole('button', { name: /Build a module project/ })).toBeDisabled();
  });

  it('applies the lessons, and shows the module\'s test, from its own buttons', async () => {
    const user = userEvent.setup();
    const handlers = show(reading);
    await user.click(screen.getByRole('button', { name: /Apply/ }));
    expect(handlers.onApply).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('button', { name: 'Test of Reading a tide table' }));
    expect(handlers.onShowModuleTest).toHaveBeenCalledWith('Reading a tide table');
  });

  it('shows no module test, and no project, while the course has no module', () => {
    show(undefined);
    expect(screen.queryByRole('button', { name: /^Test of/ })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Build a module project/ })).toBeDisabled();
  });
});
