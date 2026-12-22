import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import {
  WorkspaceContextStrip,
  type PreparationControls,
  type WorkspaceContextStripProps,
} from '@/features/learning/curriculum/WorkspaceContextStrip';
import type { LearningModuleDto } from '@/lib/bindings';
import '@/tests/interactionDom';

const tides: LearningModuleDto = {
  id: 'module-tides',
  title: 'Why the tides turn',
  summary: 'Moon and sun pull the sea two ways at once.',
  outcomes: ['Explain a spring tide', 'Read a tide table'],
  lessons: [],
};

function preparing(overrides: Partial<PreparationControls> = {}): PreparationControls {
  return {
    courseLine: 'Preparing 2 of 5 lessons',
    paceMinutes: 4,
    attentionCount: 0,
    bannerMinimized: false,
    onManage: vi.fn(),
    onShowBanner: vi.fn(),
    prepareModule: { disabled: false, onPrepare: vi.fn() },
    ...overrides,
  };
}

function strip(overrides: Partial<WorkspaceContextStripProps> = {}) {
  const props: WorkspaceContextStripProps = {
    tab: 'lessons',
    modules: [tides],
    module: tides,
    lessonId: '',
    disabled: false,
    onModuleChange: vi.fn(),
    onLessonChange: vi.fn(),
    citations: { show: false, evidence: null, onOpen: vi.fn() },
    preparation: preparing(),
    contextVisible: true,
    onToggleContext: vi.fn(),
    ...overrides,
  };
  return { props, ...render(<WorkspaceContextStrip {...props} />) };
}

const preparationGroup = () => screen.getByRole('group', { name: 'Lesson preparation controls' });

describe('WorkspaceContextStrip', () => {
  it('adds the course line, Prepare all lessons and the outline toggle on the Lessons tab', async () => {
    const user = userEvent.setup();
    const { props } = strip({ tab: 'lessons' });

    expect(within(preparationGroup()).getByText('Preparing 2 of 5 lessons')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Prepare all lessons' }));
    expect(props.preparation?.prepareModule?.onPrepare).toHaveBeenCalledTimes(1);

    const toggle = screen.getByRole('button', { name: /Outline & notes/ });
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    await user.click(toggle);
    expect(props.onToggleContext).toHaveBeenCalledTimes(1);
  });

  it.each(['recall', 'plan', 'sources', 'workbench'] as const)('keeps only the course controls on the %s tab', (tab) => {
    strip({ tab, preparation: preparing({ attentionCount: 1 }) });

    expect(within(preparationGroup()).getByRole('button', { name: /Preparation/ })).toBeVisible();
    expect(screen.getByRole('group', { name: 'View options' })).toBeVisible();
    expect(screen.queryByText('Preparing 2 of 5 lessons')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Prepare all lessons' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Outline & notes/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('heading', { level: 2 })).not.toBeInTheDocument();
  });

  it('leaves preparation out while there is nothing to report or start', () => {
    const quiet = preparing({ courseLine: null, prepareModule: null });
    const { unmount } = strip({ tab: 'lessons', preparation: quiet });
    expect(screen.queryByRole('group', { name: 'Lesson preparation controls' })).not.toBeInTheDocument();
    unmount();

    strip({ tab: 'plan', preparation: preparing() });
    expect(screen.queryByRole('group', { name: 'Lesson preparation controls' })).not.toBeInTheDocument();
  });

  it('shows only the syllabus on Import & export, and nothing without one', () => {
    const { container, unmount } = strip({ tab: 'portability' });
    expect(container).toBeEmptyDOMElement();
    unmount();

    strip({ tab: 'portability', syllabus: <button type="button">Syllabus</button> });
    expect(screen.getByRole('button', { name: 'Syllabus' })).toBeVisible();
    expect(screen.queryByRole('group', { name: 'View options' })).not.toBeInTheDocument();
  });

  it('has no preparation controls until the course is accepted', () => {
    strip({ tab: 'lessons', preparation: null });

    expect(screen.queryByRole('group', { name: 'Lesson preparation controls' })).not.toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'View options' })).toBeVisible();
  });

  it('counts the jobs that need attention on the Preparation button and opens the queue from it', async () => {
    const user = userEvent.setup();
    const { props } = strip({ preparation: preparing({ attentionCount: 3 }) });

    const button = within(preparationGroup()).getByRole('button', { name: /Preparation/ });
    expect(button).toHaveTextContent('3');
    await user.click(button);
    expect(props.preparation?.onManage).toHaveBeenCalledTimes(1);
  });

  it('offers to show the preparation banner only while it is minimized', async () => {
    const user = userEvent.setup();
    const { props, unmount } = strip({ preparation: preparing({ bannerMinimized: false }) });
    expect(screen.queryByRole('button', { name: 'Show lesson preparation' })).not.toBeInTheDocument();
    unmount();

    const minimized = strip({ preparation: preparing({ bannerMinimized: true }) });
    await user.click(screen.getByRole('button', { name: 'Show lesson preparation' }));
    expect(minimized.props.preparation?.onShowBanner).toHaveBeenCalledTimes(1);
    expect(props.preparation?.onShowBanner).not.toHaveBeenCalled();
  });

  it('leaves out Prepare all lessons when the module has nothing to prepare, and disables it while busy', () => {
    const { unmount } = strip({ preparation: preparing({ prepareModule: null }) });
    expect(screen.queryByRole('button', { name: 'Prepare all lessons' })).not.toBeInTheDocument();
    unmount();

    strip({ preparation: preparing({ prepareModule: { disabled: true, onPrepare: vi.fn() } }) });
    expect(screen.getByRole('button', { name: 'Prepare all lessons' })).toBeDisabled();
  });

  it('lists the module outcomes in its details', async () => {
    const user = userEvent.setup();
    strip({ tab: 'recall' });

    await user.click(screen.getByRole('button', { name: 'Module details' }));
    expect(screen.getByText(tides.summary)).toBeVisible();
    expect(screen.getByRole('heading', { name: 'Outcomes' })).toBeVisible();
    expect(screen.getByText('Explain a spring tide')).toBeVisible();
    expect(screen.getByText('Read a tide table')).toBeVisible();
  });

  it('lists each of two outcomes that read alike, under keys of their own', async () => {
    const user = userEvent.setup();
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      strip({ tab: 'recall', module: { ...tides, outcomes: ['Read a tide table', 'Read a tide table'] } });

      await user.click(screen.getByRole('button', { name: 'Module details' }));
      expect(screen.getAllByText('Read a tide table')).toHaveLength(2);
      const duplicateKeys = error.mock.calls.filter(([message]) => String(message).includes('same key'));
      expect(duplicateKeys).toEqual([]);
    } finally {
      error.mockRestore();
    }
  });

  it('names the module for a screen reader, and offers its details, only while the course has one', () => {
    const { unmount } = strip({ tab: 'lessons' });
    expect(screen.getByRole('heading', { level: 2, name: tides.title })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Module details' })).toBeVisible();
    unmount();

    strip({ tab: 'lessons', modules: [], module: undefined });
    expect(screen.queryByRole('heading', { level: 2 })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Module details' })).not.toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'View options' })).toBeVisible();
  });
});
