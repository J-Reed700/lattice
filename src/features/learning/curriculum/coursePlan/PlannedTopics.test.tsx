import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { emptyPlan, entry, ok, planView, topics } from '@/features/learning/curriculum/coursePlan/coursePlanFixtures';
import { CoursePlanStatus, LessonTopics } from '@/features/learning/curriculum/coursePlan/PlannedTopics';

const api = vi.hoisted(() => ({ get: vi.fn(), plan: vi.fn() }));
vi.mock('@/lib/api', () => ({ default: { getLearningCoursePlan: api.get, planLearningCourse: api.plan } }));

function show(ui: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

describe("a lesson's planned topics", () => {
  it('shows the ideas as one line and keeps terms, actions and contrast behind a disclosure', () => {
    const planned = topics('lesson-1', { ideas: ['The cardiac cycle', 'Valves'], terms: ['Systole'], actions: ['Trace a beat'], contrast: 'Pulse is not pressure' });
    show(<LessonTopics entry={entry('lesson-1', { topics: planned })} />);
    expect(screen.getByText('The cardiac cycle · Valves')).toBeVisible();
    const disclosure = screen.getByRole('group');
    expect(disclosure.tagName).toBe('DETAILS');
    expect(within(disclosure).getByText('Systole')).toBeInTheDocument();
    expect(within(disclosure).getByText('Trace a beat')).toBeInTheDocument();
    expect(within(disclosure).getByText('Pulse is not pressure')).toBeInTheDocument();
    expect(disclosure).not.toHaveAttribute('open');
  });

  it('offers no disclosure when there are only ideas to show', () => {
    show(<LessonTopics entry={entry('lesson-1', { topics: topics('lesson-1', { ideas: ['Only ideas'], terms: [], actions: [], contrast: '  ' }) })} />);
    expect(screen.getByText('Only ideas')).toBeVisible();
    expect(screen.queryByText('More topics')).not.toBeInTheDocument();
    expect(screen.queryByRole('group')).not.toBeInTheDocument();
  });

  it('shows nothing for a lesson the plan does not list', () => {
    const { container } = show(<LessonTopics entry={undefined} />);
    expect(container).toBeEmptyDOMElement();
  });
});

describe('the course plan status', () => {
  beforeEach(() => vi.resetAllMocks());

  it('says the topics are being planned', () => {
    show(<CoursePlanStatus programId="program-1" plan={emptyPlan('planning')} />);
    expect(screen.getByText('Planning topics…')).toBeVisible();
  });

  it('says why planning failed and plans again on Try again', async () => {
    const user = userEvent.setup();
    api.plan.mockResolvedValue(ok(emptyPlan('planning')));
    show(<CoursePlanStatus programId="program-1" plan={emptyPlan('failed', 'The model stopped.')} />);
    expect(screen.getByText("Couldn't plan topics: The model stopped.")).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(api.plan).toHaveBeenCalledWith({ programId: 'program-1' }));
  });

  it('ends the sentence with no colon when the failure has no message', () => {
    show(<CoursePlanStatus programId="program-1" plan={emptyPlan('failed')} />);
    expect(screen.getByText("Couldn't plan topics.")).toBeVisible();
  });

  it('offers to plan topics when there is no plan, and plans on click', async () => {
    const user = userEvent.setup();
    api.plan.mockResolvedValue(ok(emptyPlan('planning')));
    show(<CoursePlanStatus programId="program-1" plan={emptyPlan('none')} />);
    await user.click(screen.getByRole('button', { name: 'Plan topics' }));
    await waitFor(() => expect(api.plan).toHaveBeenCalledWith({ programId: 'program-1' }));
  });

  it('says nothing once the topics are planned, or while the plan loads', () => {
    const planned = show(<CoursePlanStatus programId="program-1" plan={planView([entry('lesson-1')])} />);
    expect(planned.container).toBeEmptyDOMElement();
    planned.unmount();
    const loading = show(<CoursePlanStatus programId="program-1" plan={undefined} />);
    expect(loading.container).toBeEmptyDOMElement();
    expect(api.get).not.toHaveBeenCalled();
  });
});
