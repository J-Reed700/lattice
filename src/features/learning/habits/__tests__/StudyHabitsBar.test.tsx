import type { ComponentProps } from 'react';

import { act, fireEvent, render, renderHook, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useFocusTimer } from '../focusTimer';
import { RetentionFrameworksModal, RETENTION_FRAMEWORKS } from '../RetentionFrameworksModal';
import { StudyHabitsBar } from '../StudyHabitsBar';
import { CHECKLIST_ITEMS, HABIT_CHECKLIST_STORAGE_KEY } from '../types';
import { useHabitChecklist } from '../useHabitChecklist';

import type { FrameworkAction } from '../types';

const TIMER_BUTTON = { name: 'Focus timer and study habits' };

/** The countdown the toolbar button shows, which is what is in view while the popover is shut. */
const toolbarReadout = () => within(screen.getByRole('button', TIMER_BUTTON)).getByText(/^\d\d:\d\d$/);

async function openTimer(props: ComponentProps<typeof StudyHabitsBar> = {}) {
  const user = userEvent.setup();
  render(<StudyHabitsBar {...props} />);
  await user.click(screen.getByRole('button', TIMER_BUTTON));
  return user;
}

/** Runs one full 30-minute block, then starts the next from the same preset. */
function studyThroughBlocks(blocks: number) {
  for (let block = 0; block < blocks; block += 1) {
    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      vi.advanceTimersByTime(30 * 60 * 1000);
    });
  }
}

describe('StudyHabitsBar and its focus timer', () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.clearAllMocks();
  });

  afterEach(() => {
    // The timer outlives the toolbar, so each test starts it afresh, while the
    // fake clock still holds the interval that is to stop.
    useFocusTimer.setState(useFocusTimer.getInitialState(), true);
    vi.useRealTimers();
    window.localStorage.clear();
  });

  it('reads 30:00 on the toolbar, and the popover offers the presets, Start and Reset', async () => {
    await openTimer();

    expect(toolbarReadout()).toHaveTextContent('30:00');
    for (const name of ['30 min', '45 min', '25 min', '5 min']) {
      expect(screen.getByRole('button', { name })).toBeInTheDocument();
    }
    expect(screen.getByRole('button', { name: 'Start focus timer' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Reset timer' })).toBeInTheDocument();
  });

  it('shows the length of the chosen preset on the toolbar', async () => {
    const user = await openTimer();

    await user.click(screen.getByRole('button', { name: '45 min' }));
    expect(toolbarReadout()).toHaveTextContent('45:00');
    await user.click(screen.getByRole('button', { name: '25 min' }));
    expect(toolbarReadout()).toHaveTextContent('25:00');
    await user.click(screen.getByRole('button', { name: '5 min' }));
    expect(toolbarReadout()).toHaveTextContent('05:00');
    await user.click(screen.getByRole('button', { name: '30 min' }));
    expect(toolbarReadout()).toHaveTextContent('30:00');
  });

  it('counts down while running, holds while paused and starts over on reset', async () => {
    await openTimer();
    vi.useFakeTimers();

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(toolbarReadout()).toHaveTextContent('29:59');
    act(() => {
      vi.advanceTimersByTime(59_000);
    });
    expect(toolbarReadout()).toHaveTextContent('29:00');

    fireEvent.click(screen.getByRole('button', { name: 'Pause focus timer' }));
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(toolbarReadout()).toHaveTextContent('29:00');

    fireEvent.click(screen.getByRole('button', { name: 'Reset timer' }));
    expect(toolbarReadout()).toHaveTextContent('30:00');
  });

  it('stops at 00:00, and the next start begins the preset again', async () => {
    const user = await openTimer();
    await user.click(screen.getByRole('button', { name: '5 min' }));
    vi.useFakeTimers();

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      vi.advanceTimersByTime(5 * 60 * 1000);
    });
    expect(toolbarReadout()).toHaveTextContent('00:00');

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    expect(toolbarReadout()).toHaveTextContent('05:00');
  });

  it('keeps counting while the toolbar is away, and shows the same time when it comes back', async () => {
    const user = userEvent.setup();
    const toolbar = render(<StudyHabitsBar />);
    await user.click(screen.getByRole('button', TIMER_BUTTON));
    vi.useFakeTimers();

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    toolbar.unmount();
    act(() => {
      vi.advanceTimersByTime(5_000);
    });

    render(<StudyHabitsBar />);
    expect(toolbarReadout()).toHaveTextContent('29:45');
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(toolbarReadout()).toHaveTextContent('29:44');
  });

  it('shows the time that has passed on the clock when the system held its timers back', async () => {
    await openTimer();
    vi.useFakeTimers();

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      // A minute goes by without a tick; the next one lands a second later.
      vi.setSystemTime(Date.now() + 60_000);
      vi.advanceTimersByTime(1000);
    });
    expect(toolbarReadout()).toHaveTextContent('28:59');
  });

  it('does not read the seconds out, and says once that the timer finished', async () => {
    const user = await openTimer();
    await user.click(screen.getByRole('button', { name: '5 min' }));
    expect(screen.getByRole('dialog').querySelector('[aria-live]')).toBeNull();
    vi.useFakeTimers();

    fireEvent.click(screen.getByRole('button', { name: 'Start focus timer' }));
    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(4 * 60_000);
    });
    expect(screen.getByRole('status')).toHaveTextContent('Focus timer finished');
  });

  it('suggests a break after 90 minutes of study without one, and taking it starts a 5-minute break', async () => {
    await openTimer();
    vi.useFakeTimers();

    studyThroughBlocks(2);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    studyThroughBlocks(1);

    expect(screen.getByRole('alert')).toHaveTextContent('Time for a break (90m continuous)');
    fireEvent.click(screen.getByRole('button', { name: '5-min Break' }));
    expect(toolbarReadout()).toHaveTextContent('05:00');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('lets the learner dismiss the break suggestion', async () => {
    await openTimer();
    vi.useFakeTimers();

    studyThroughBlocks(3);
    expect(screen.getByRole('alert')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('does not render a non-functional focus guard toggle in the timer popover', async () => {
    await openTimer();
    expect(screen.queryByRole('button', { name: 'Focus guard' })).not.toBeInTheDocument();
    expect(screen.queryByText(/Single-tasking active/)).not.toBeInTheDocument();
  });
});

describe('RetentionFrameworksModal and Core Retention Strategies', () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.clearAllMocks();
  });

  afterEach(() => {
    window.localStorage.clear();
  });

  it('exports RETENTION_FRAMEWORKS metadata containing all 6 core evidence-based strategies', () => {
    expect(RETENTION_FRAMEWORKS).toHaveLength(6);
    const ids = RETENTION_FRAMEWORKS.map((f) => f.id);
    expect(ids).toEqual([
      'recall-dump',
      'spaced-repetition',
      'feynman',
      'interleaving',
      'dual-coding',
      'handwritten-notes',
    ]);
  });

  it('opens the guide from StudyHabitsBar and states each technique’s evidence without invented figures', async () => {
    const user = userEvent.setup();
    render(<StudyHabitsBar />);
    await user.click(screen.getByRole('button', { name: 'How to learn so it lasts' }));
    expect(screen.getByRole('heading', { name: 'How to learn so it lasts' })).toBeInTheDocument();
    for (const framework of RETENTION_FRAMEWORKS) {
      expect(screen.getByText(framework.title)).toBeInTheDocument();
      expect(screen.getByText(framework.description)).toBeInTheDocument();
      expect(screen.getByRole('button', { name: framework.actionLabel })).toBeInTheDocument();
    }
    expect(screen.getAllByText('Strong evidence')).toHaveLength(2);
    expect(screen.getAllByText('Moderate evidence')).toHaveLength(3);
    expect(screen.getAllByText('Mixed evidence')).toHaveLength(1);
    // No retention percentages, and no institution's name standing in for a study.
    const text = document.body.textContent ?? '';
    expect(text).not.toMatch(/\d+ ?%|Harvard|Mayo/);
  });

  it('cites every technique and habit with a DOI link', () => {
    for (const framework of RETENTION_FRAMEWORKS) expect(framework.citations.length).toBeGreaterThan(0);
    for (const item of CHECKLIST_ITEMS) expect(item.citations.length).toBeGreaterThan(0);
    render(<RetentionFrameworksModal open onOpenChange={vi.fn()} />);
    const recall = screen.getAllByRole('link', { name: 'Roediger & Karpicke, 2006' })[0];
    expect(recall).toHaveAttribute('href', 'https://doi.org/10.1111/j.1467-9280.2006.01693.x');
    expect(recall).toHaveAttribute('target', '_blank');
    expect(recall).toHaveAttribute('rel', 'noreferrer');
  });

  it('selects the technique and closes for every technique’s action', async () => {
    const user = userEvent.setup();
    for (const framework of RETENTION_FRAMEWORKS) {
      const handleSelect = vi.fn();
      const handleOpenChange = vi.fn();
      const { unmount } = render(
        <RetentionFrameworksModal open onOpenChange={handleOpenChange} onSelectFramework={handleSelect} />
      );
      await user.click(screen.getByRole('button', { name: framework.actionLabel }));
      expect(handleSelect).toHaveBeenCalledWith(framework.id satisfies FrameworkAction);
      expect(handleOpenChange).toHaveBeenCalledWith(false);
      unmount();
    }
  });

  it('disables course-scoped actions when no active course exists while keeping interleaving enabled', async () => {
    const user = userEvent.setup();
    const handleSelect = vi.fn();
    const handleOpenChange = vi.fn();
    render(
      <RetentionFrameworksModal
        open
        onOpenChange={handleOpenChange}
        onSelectFramework={handleSelect}
        hasActiveCourse={false}
      />,
    );

    for (const framework of RETENTION_FRAMEWORKS) {
      const button = screen.getByRole('button', { name: framework.actionLabel });
      if (framework.id === 'interleaving') {
        expect(button).toBeEnabled();
      } else {
        expect(button).toBeDisabled();
      }
    }
    expect(screen.getAllByText('Start a course to open this tool.')).toHaveLength(5);

    await user.click(screen.getByRole('button', { name: 'Open mixed review' }));
    expect(handleSelect).toHaveBeenCalledWith('interleaving');
    expect(handleOpenChange).toHaveBeenCalledWith(false);
  });
});

describe('Study habits checklist', () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.clearAllMocks();
  });

  afterEach(() => {
    window.localStorage.clear();
  });

  it('lists what the evidence does not support', () => {
    render(<RetentionFrameworksModal open onOpenChange={vi.fn()} initialTab="habits" />);
    expect(screen.getByRole('heading', { name: 'What the evidence does not support' })).toBeInTheDocument();
    expect(screen.getByText(/learning style/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Pashler et al., 2008' })).toHaveAttribute('href', 'https://doi.org/10.1111/j.1539-6053.2009.01038.x');
  });

  it('renders every checklist item', () => {
    render(<RetentionFrameworksModal open onOpenChange={vi.fn()} initialTab="habits" />);
    for (const item of CHECKLIST_ITEMS) expect(screen.getByText(item.label)).toBeInTheDocument();
  });

  it('toggles checklist items, persists to localStorage under the correct key, and updates progress', async () => {
    const user = userEvent.setup();
    render(<RetentionFrameworksModal open onOpenChange={vi.fn()} initialTab="habits" />);

    expect(screen.getByText('0 of 6')).toBeInTheDocument();
    await user.click(screen.getByText('Slept well after studying'));
    expect(screen.getByText('1 of 6')).toBeInTheDocument();

    const raw = window.localStorage.getItem(HABIT_CHECKLIST_STORAGE_KEY);
    expect(raw).toBeTruthy();
    expect(JSON.parse(raw!)['sleep-consolidation']).toBe(true);

    await user.click(screen.getByText('Did some aerobic exercise'));
    expect(screen.getByText('2 of 6')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Reset/i }));
    expect(screen.getByText('0 of 6')).toBeInTheDocument();
    expect(window.localStorage.getItem(HABIT_CHECKLIST_STORAGE_KEY)).toBeNull();
  });

  it('opens the habits tab directly from the Habits button in the timer popover', async () => {
    const user = await openTimer();
    await user.click(screen.getByRole('button', { name: /^Habits/ }));
    expect(screen.getByText('Today’s study habits')).toBeInTheDocument();
  });

  it('counts the habits already checked on the Habits button', async () => {
    window.localStorage.setItem(
      HABIT_CHECKLIST_STORAGE_KEY,
      JSON.stringify({
        'sleep-consolidation': true,
        'aerobic-movement': true,
        'focused-block': true,
      })
    );

    await openTimer();

    expect(screen.getByRole('button', { name: /^Habits/ })).toHaveTextContent('3/6');
  });

  it('allows switching between tabs in RetentionFrameworksModal', async () => {
    const user = userEvent.setup();
    render(<RetentionFrameworksModal open onOpenChange={vi.fn()} initialTab="frameworks" />);

    expect(screen.getByText('Retrieval practice')).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: /Habits/i }));
    expect(screen.getByText('Today’s study habits')).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: /Techniques/i }));
    expect(screen.getByText('Retrieval practice')).toBeInTheDocument();
  });

  it('hands the chosen technique to the owner when it is picked in the StudyHabitsBar guide', async () => {
    const user = userEvent.setup();
    const handleSelect = vi.fn();
    render(<StudyHabitsBar onSelectFramework={handleSelect} />);

    await user.click(screen.getByRole('button', { name: 'How to learn so it lasts' }));
    await user.click(screen.getByRole('button', { name: 'Open free recall' }));

    expect(handleSelect).toHaveBeenCalledWith('recall-dump');
  });
});

describe('useHabitChecklist hook functionality', () => {
  beforeEach(() => {
    window.localStorage.clear();
    vi.clearAllMocks();
  });

  it('manages item state, checks completion, and responds to storage / custom events', () => {
    const { result } = renderHook(() => useHabitChecklist());

    expect(result.current.completedCount).toBe(0);
    expect(result.current.isComplete).toBe(false);

    // setItemState
    act(() => {
      result.current.setItemState('sleep-consolidation', true);
    });
    expect(result.current.completedCount).toBe(1);
    expect(result.current.checklist['sleep-consolidation']).toBe(true);

    // toggleItem
    act(() => {
      result.current.toggleItem('sleep-consolidation');
    });
    expect(result.current.checklist['sleep-consolidation']).toBe(false);

    // Complete all items to verify isComplete
    act(() => {
      for (const item of CHECKLIST_ITEMS) {
        result.current.setItemState(item.id, true);
      }
    });
    expect(result.current.isComplete).toBe(true);
    expect(result.current.completedCount).toBe(result.current.totalCount);

    // resetAll
    act(() => {
      result.current.resetAll();
    });
    expect(result.current.completedCount).toBe(0);
    expect(result.current.isComplete).toBe(false);

    // Simulate external update via storage event
    window.localStorage.setItem(
      HABIT_CHECKLIST_STORAGE_KEY,
      JSON.stringify({ 'aerobic-movement': true })
    );
    act(() => {
      window.dispatchEvent(new Event('storage'));
    });
    expect(result.current.checklist['aerobic-movement']).toBe(true);

    // Simulate lattice custom event
    window.localStorage.setItem(
      HABIT_CHECKLIST_STORAGE_KEY,
      JSON.stringify({ 'focused-block': true })
    );
    act(() => {
      window.dispatchEvent(new CustomEvent('lattice:habit-checklist-update'));
    });
    expect(result.current.checklist['focused-block']).toBe(true);
  });

  it('handles invalid JSON in localStorage safely', () => {
    window.localStorage.setItem(HABIT_CHECKLIST_STORAGE_KEY, 'not-valid-json{{{');
    const { result } = renderHook(() => useHabitChecklist());
    expect(result.current.checklist).toEqual({});
  });
});
