import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';

import { DatePicker } from './DatePicker';

const NOW = new Date(2026, 9, 24, 9, 30);
const trigger = () => screen.getByRole('button', { name: /Choose date/ });
const calendar = () => screen.queryByRole('dialog', { name: 'Date picker calendar' });
const day = (label: RegExp) => screen.getByRole('button', { name: label });

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] });
  vi.setSystemTime(NOW);
});
afterEach(() => vi.useRealTimers());

describe('DatePicker', () => {
  it('shows the placeholder and picks a day', () => {
    const onSelect = vi.fn();
    render(<DatePicker onSelect={onSelect} placeholder="Harvest date" />);
    expect(trigger()).toHaveTextContent('Harvest date');
    expect(trigger()).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(trigger());
    expect(trigger()).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(day(/October 20th, 2026/));
    expect(onSelect).toHaveBeenCalledWith(new Date(2026, 9, 20));
    expect(calendar()).not.toBeInTheDocument();
  });

  it('shows the chosen date in the given format and clears it without opening', () => {
    const onSelect = vi.fn();
    const { rerender } = render(<DatePicker onSelect={onSelect} selected={new Date(2026, 9, 21)} />);
    expect(trigger()).toHaveTextContent('Oct 21, 2026');
    rerender(<DatePicker onSelect={onSelect} selected={new Date(2026, 9, 21)} dateFormat="yyyy-MM-dd" />);
    expect(trigger()).toHaveTextContent('2026-10-21');
    fireEvent.click(screen.getByRole('button', { name: 'Clear date' }));
    expect(onSelect).toHaveBeenCalledWith(undefined);
    expect(calendar()).not.toBeInTheDocument();
  });

  it('cannot be opened or cleared while disabled', () => {
    render(<DatePicker onSelect={vi.fn()} selected={new Date(2026, 9, 21)} disabled />);
    expect(trigger()).toBeDisabled();
    expect(screen.queryByRole('button', { name: 'Clear date' })).not.toBeInTheDocument();
    fireEvent.click(trigger());
    expect(calendar()).not.toBeInTheDocument();
  });

  it('picks today from the quick action', () => {
    const onSelect = vi.fn();
    render(<DatePicker onSelect={onSelect} />);
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole('button', { name: 'Today' }));
    expect(onSelect).toHaveBeenCalledWith(NOW);
    expect(calendar()).not.toBeInTheDocument();
  });

  it('closes from its button, Escape, the trigger or a click outside, but not a click inside', async () => {
    const user = userEvent.setup();
    render(<div><DatePicker onSelect={vi.fn()} /><p>Outside</p></div>);
    await user.click(trigger());
    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect(calendar()).not.toBeInTheDocument();

    await user.click(trigger());
    await user.keyboard('{Escape}');
    expect(calendar()).not.toBeInTheDocument();

    await user.click(trigger());
    await user.click(screen.getByRole('grid'));
    expect(calendar()).toBeInTheDocument();
    await user.click(screen.getByText('Outside'));
    expect(calendar()).not.toBeInTheDocument();

    await user.click(trigger());
    await user.click(trigger());
    expect(calendar()).not.toBeInTheDocument();
  });

  it('can be named, and describes itself with the day shown', () => {
    render(<DatePicker onSelect={vi.fn()} aria-label="Valid from" selected={new Date(2026, 9, 21)} />);
    const named = screen.getByRole('button', { name: 'Valid from' });
    expect(named).toHaveAccessibleDescription('Oct 21, 2026');
  });

  it('opens on the month of the chosen day', () => {
    render(<DatePicker onSelect={vi.fn()} selected={new Date(2027, 2, 9)} />);
    fireEvent.click(trigger());
    expect(day(/March 15th, 2027/)).toBeInTheDocument();
  });

  it('opens on the first allowed month, and does not offer today outside the range', () => {
    render(<DatePicker onSelect={vi.fn()} minDate={new Date(2027, 0, 5)} />);
    fireEvent.click(trigger());
    expect(day(/January 5th, 2027/)).toHaveFocus();
    expect(screen.getByRole('button', { name: 'Today' })).toBeDisabled();
  });

  it('disables days outside the allowed range', () => {
    render(<DatePicker onSelect={vi.fn()} minDate={new Date(2026, 9, 10)} maxDate={new Date(2026, 9, 25)} />);
    fireEvent.click(trigger());
    expect(day(/October 5th, 2026/)).toBeDisabled();
    expect(day(/October 28th, 2026/)).toBeDisabled();
    expect(day(/October 15th, 2026/)).toBeEnabled();
  });

  it('portals the calendar dialog to document.body, supports custom aria-label, uses v9 styling, and restores focus on close', async () => {
    const onSelect = vi.fn();
    const { container } = render(
      <div className="overflow-hidden">
        <DatePicker onSelect={onSelect} aria-label="Valid until" />
      </div>,
    );
    const customTrigger = screen.getByRole('button', { name: 'Valid until' });
    fireEvent.click(customTrigger);

    const dialog = calendar()!;
    expect(dialog).toBeInTheDocument();
    // Portaled outside the overflow-hidden container directly under document.body.
    expect(container.contains(dialog)).toBe(false);
    expect(document.body.contains(dialog)).toBe(true);
    // Uses react-day-picker v9 grid/caption/day_button classes (not ignored v8 keys).
    expect(dialog.querySelector('table')).toHaveClass('border-collapse');

    // Closing via Escape restores focus to the trigger button.
    const closeBtn = screen.getByRole('button', { name: 'Close' });
    closeBtn.focus();
    expect(document.activeElement).toBe(closeBtn);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(calendar()).not.toBeInTheDocument();
    await waitFor(() => expect(customTrigger).toHaveFocus());

    // Closing via day selection also restores focus to the trigger button.
    fireEvent.click(customTrigger);
    const dayBtn = day(/October 20th, 2026/);
    dayBtn.focus();
    fireEvent.click(dayBtn);
    expect(calendar()).not.toBeInTheDocument();
    await waitFor(() => expect(customTrigger).toHaveFocus());
  });

  // user-event refuses to click what `pointer-events: none` covers, as a browser would.
  it('works inside a modal dialog, and Escape closes the calendar only', async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onOpenChange = vi.fn();
    render(
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent aria-describedby={undefined} hideClose>
          <DialogTitle>Memory</DialogTitle>
          <DatePicker onSelect={onSelect} />
        </DialogContent>
      </Dialog>,
    );

    await user.click(trigger());
    await user.click(day(/October 20th, 2026/));
    expect(onSelect).toHaveBeenCalledWith(new Date(2026, 9, 20));

    await user.click(trigger());
    expect(day(/October 24th, 2026/)).toHaveFocus();
    await user.keyboard('{Escape}');
    expect(calendar()).not.toBeInTheDocument();
    await waitFor(() => expect(trigger()).toHaveFocus());
    expect(onOpenChange).not.toHaveBeenCalled();

    await user.keyboard('{Escape}');
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
