import { describe, expect, it } from 'vitest';

import type { LearningLessonDto, LearningModuleDto, LearningProgramDto } from '@/lib/bindings';

import { isFinalModule, moduleProjectBrief } from './moduleProject';

const lesson = (title: string) => ({ id: title, title }) as unknown as LearningLessonDto;
const module = (id: string, overrides: Partial<LearningModuleDto>): LearningModuleDto => ({
  id, title: id, summary: '', outcomes: [], lessons: [], ...overrides,
});

const clay = module('clay', {
  summary: 'How clay behaves from wet to bone dry.',
  outcomes: ['Wedge a clay body evenly'],
  lessons: [lesson('Reading the clay'), lesson('Wedging')],
});
const glaze = module('glaze', {
  summary: 'What a glaze does in the kiln.',
  outcomes: ['Fire a test tile'],
  lessons: [lesson('Mixing a glaze')],
  project: {
    title: 'A matched pair of cups',
    brief: 'Throw two cups and glaze them to match.',
    deliverables: ['two cups', 'a firing log'],
    successCriteria: ['the glaze does not craze', 'the cups hold water'],
  } as LearningModuleDto['project'],
});
const course = {
  summary: { goal: 'Make a set of functional stoneware' },
  modules: [clay, glaze],
} as unknown as LearningProgramDto;

describe('moduleProjectBrief', () => {
  it('shapes a project from the one module, with its own milestone when it has one', () => {
    const brief = moduleProjectBrief(course, clay);
    expect(brief).toMatch(/^Create a module project for Make a set of functional stoneware\./);
    expect(brief).toContain('Project progression: How clay behaves from wet to bone dry.');
    expect(brief).toContain('Outcomes: Wedge a clay body evenly.');
    expect(brief).toContain('Build on these lessons: Reading the clay; Wedging.');
    expect(brief).not.toContain('Fire a test tile');
  });

  it('brings the whole course together in the project of the module that closes it', () => {
    const brief = moduleProjectBrief(course, glaze);
    expect(brief).toMatch(/^Create a final capstone integrating the complete course for Make a set of functional stoneware\./);
    expect(brief).toContain(
      'Project progression: How clay behaves from wet to bone dry. | A matched pair of cups: Throw two cups and glaze them to match. '
      + 'Deliverables: two cups; a firing log. Success criteria: the glaze does not craze; the cups hold water.',
    );
    expect(brief).toContain('Outcomes: Wedge a clay body evenly; Fire a test tile.');
    expect(brief).toContain('Build on these lessons: Reading the clay; Wedging; Mixing a glaze.');
  });
});

describe('isFinalModule', () => {
  it('is true of the last module only', () => {
    expect(isFinalModule(course, glaze)).toBe(true);
    expect(isFinalModule(course, clay)).toBe(false);
  });
});
