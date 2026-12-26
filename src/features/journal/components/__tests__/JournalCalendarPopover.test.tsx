import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import { JournalCalendarPopover } from '@/features/journal/components/JournalCalendarPopover';

const NOW = new Date(2026, 9, 24, 9, 30);

describe('JournalCalendarPopover', () => {
  beforeAll(async () => {
    // Pre-warm the React.lazy('react-day-picker') chunk so Suspense resolves promptly.
    await import('react-day-picker');
  });

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(NOW);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('renders with react-day-picker v9 styling, marks dates with entries, and jumps on click', async () => {
    const onJumpToEntry = vi.fn();
    render(
      <JournalCalendarPopover
        entries={[
          {
            id: 'entry-1',
            title: 'October 20 reflection',
            updatedAt: new Date(2026, 9, 20, 14, 0).toISOString(),
            messageCount: 2,
          },
        ]}
        onJumpToEntry={onJumpToEntry}
      />,
    );

    const trigger = screen.getByRole('button', { name: 'Open date picker' });
    fireEvent.click(trigger);

    const day20 = await screen.findByRole('button', { name: /October 20th, 2026/ }, { timeout: 5_000 });
    // v9 month_grid class applied to the table and modifier class applied to the day cell.
    expect(day20.closest('table')).toHaveClass('border-collapse');
    expect(day20.closest('td')).toHaveClass('journal-day-has-entry');

    fireEvent.click(day20);
    expect(onJumpToEntry).toHaveBeenCalledWith('entry-1');
    await waitFor(() => expect(screen.queryByRole('button', { name: /October 20th, 2026/ })).not.toBeInTheDocument());
  });
});
