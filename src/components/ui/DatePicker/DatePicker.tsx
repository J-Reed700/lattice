import { useId, useRef, useState } from 'react';

import { differenceInCalendarDays, format } from 'date-fns';
import { Calendar, X } from 'lucide-react';
import { DayPicker } from 'react-day-picker';
import 'react-day-picker/dist/style.css';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';

/**
 * DatePicker
 *
 * Purpose: Allow users to select dates with a calendar interface
 *
 * Features:
 * - Calendar popover on click
 * - Date formatting with date-fns
 * - Keyboard navigation
 * - Clear button for resetting selection
 * - Today button for quick selection
 * - Min/max date constraints
 * - Click outside to close; Escape closes the calendar only, not a dialog around it
 *
 * States: closed, open, selected, disabled
 * Accessibility: WCAG AA, keyboard navigation, ARIA labeling
 */

export interface DatePickerProps {
  selected?: Date;
  onSelect: (date: Date | undefined) => void;
  disabled?: boolean;
  placeholder?: string;
  minDate?: Date;
  maxDate?: Date;
  className?: string;
  dateFormat?: string;
  /** Names the trigger when there is more than one date to choose. */
  ariaLabel?: string;
}

export function DatePicker({
  selected,
  onSelect,
  disabled = false,
  placeholder = 'Select date',
  minDate,
  maxDate,
  className = '',
  dateFormat = 'MMM dd, yyyy',
  ariaLabel,
}: DatePickerProps) {
  const [isOpen, setIsOpen] = useState(false);
  const valueId = useId();
  const contentRef = useRef<HTMLDivElement>(null);

  // Start on the day the arrow keys move from, not on the month arrows. This
  // runs once a surrounding dialog has let go of focus.
  const focusDay = (event: Event) => {
    const day = contentRef.current?.querySelector<HTMLElement>('[role="grid"] button[tabindex="0"]');
    if (!day) return;
    event.preventDefault();
    day.focus();
  };

  const handleSelect = (date: Date | undefined) => {
    onSelect(date);
    setIsOpen(false);
  };

  const handleClear = (e: React.MouseEvent) => {
    e.stopPropagation();
    onSelect(undefined);
  };

  const handleToday = () => {
    onSelect(new Date());
    setIsOpen(false);
  };

  const todayIsAllowed =
    !(minDate && differenceInCalendarDays(new Date(), minDate) < 0) &&
    !(maxDate && differenceInCalendarDays(new Date(), maxDate) > 0);

  const displayValue = selected ? format(selected, dateFormat) : placeholder;
  // With nothing chosen, do not open on a month that is wholly before the range.
  const openOn = selected ?? (minDate && minDate > new Date() ? minDate : undefined);

  return (
    <div className={`relative inline-block ${className}`}>
      <Popover open={isOpen && !disabled} onOpenChange={setIsOpen}>
        {/* Input trigger */}
        <div className="relative flex w-full items-center">
          <PopoverTrigger asChild>
            <button
              type="button"
              disabled={disabled}
              className={`
                inline-flex
                items-center
                justify-between
                w-full
                h-8
                px-2.5
                ${selected && !disabled ? 'pr-7' : ''}
                text-ui
                bg-surface
                border
                border-border-default
                rounded-lg
                shadow-control
                hover:bg-surface-raised
                focus:outline-hidden
                focus-visible:ring-2
                focus-visible:ring-ring
                focus-visible:ring-offset-2
                focus-visible:ring-offset-bg
                disabled:opacity-50
                disabled:cursor-not-allowed
                transition-colors
                duration-fast
              `}
              aria-label={ariaLabel ?? 'Choose date'}
              aria-describedby={valueId}
            >
              <span className="flex min-w-0 items-center gap-2">
                <Calendar className="h-4 w-4 shrink-0 text-text-secondary" strokeWidth={1.75} />
                <span id={valueId} className={`truncate ${selected ? 'text-text-primary' : 'text-text-secondary'}`}>
                  {displayValue}
                </span>
              </span>
            </button>
          </PopoverTrigger>
          {selected && !disabled && (
            <button
              type="button"
              onClick={handleClear}
              className="absolute right-1.5 inline-flex h-5 w-5 items-center justify-center rounded-sm text-text-tertiary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              aria-label="Clear date"
            >
              <X className="h-3.5 w-3.5" strokeWidth={1.75} />
            </button>
          )}
        </div>

        {/* Calendar popover */}
        <PopoverContent
          ref={contentRef}
          onOpenAutoFocus={focusDay}
          align="start"
          sideOffset={8}
          collisionPadding={8}
          className="max-h-(--radix-popover-content-available-height) w-auto overflow-y-auto border border-border-subtle p-3"
          aria-label="Date picker calendar"
        >
          <DayPicker
            mode="single"
            selected={selected}
            defaultMonth={openOn}
            onSelect={handleSelect}
            disabled={[
              minDate ? { before: minDate } : false,
              maxDate ? { after: maxDate } : false,
            ].filter((x): x is { before: Date } | { after: Date } => x !== false)}
            className="date-picker-calendar"
            classNames={{
              months: 'flex flex-col space-y-4',
              month: 'space-y-4',
              caption: 'flex justify-center pt-1 relative items-center',
              caption_label: 'text-sm font-medium text-[hsl(var(--text-primary))]',
              nav: 'space-x-1 flex items-center',
              nav_button: 'h-7 w-7 bg-transparent p-0 hover:bg-[hsl(var(--surface))] rounded-md transition-colors duration-fast',
              nav_button_previous: 'absolute left-1',
              nav_button_next: 'absolute right-1',
              table: 'w-full border-collapse space-y-1',
              head_row: 'flex',
              head_cell: 'text-[hsl(var(--text-secondary))] rounded-md w-9 font-normal text-ui',
              row: 'flex w-full mt-2',
              cell: 'text-center text-sm p-0 relative has-aria-[selected]:bg-[hsl(var(--accent-muted))] first:has-aria-[selected]:rounded-l-md last:has-aria-[selected]:rounded-r-md focus-within:relative focus-within:z-20',
              day: 'h-9 w-9 p-0 font-normal hover:bg-[hsl(var(--surface))] rounded-md transition-colors duration-fast aria-selected:bg-[hsl(var(--accent))] aria-selected:text-[hsl(var(--accent-fg))] aria-selected:hover:bg-[hsl(var(--accent-hover))] aria-selected:focus:bg-[hsl(var(--accent))]',
              day_selected: 'bg-[hsl(var(--accent))] text-[hsl(var(--accent-fg))] hover:bg-[hsl(var(--accent-hover))] focus:bg-[hsl(var(--accent))]',
              day_today: 'bg-[hsl(var(--surface))] font-semibold',
              day_outside: 'text-[hsl(var(--text-tertiary))] opacity-50',
              day_disabled: 'text-[hsl(var(--text-tertiary))] opacity-50 cursor-not-allowed',
              day_hidden: 'invisible',
            }}
          />

          {/* Quick action buttons */}
          <div className="flex items-center justify-between gap-2 mt-3 pt-3 border-t border-[hsl(var(--border-subtle))]">
            <button
              type="button"
              onClick={handleToday}
              disabled={!todayIsAllowed}
              className="
                disabled:opacity-50
                disabled:pointer-events-none
                px-3
                py-1.5
                text-xs
                font-medium
                text-[hsl(var(--accent))]
                hover:text-[hsl(var(--accent-hover))]
                hover:bg-[hsl(var(--accent-muted))]
                rounded
                transition-colors
                duration-fast
                focus:outline-hidden
                focus-visible:ring-2
                focus-visible:ring-[hsl(var(--ring))]
              "
            >
              Today
            </button>
            <button
              type="button"
              onClick={() => setIsOpen(false)}
              className="
                px-3
                py-1.5
                text-xs
                font-medium
                text-[hsl(var(--text-secondary))]
                hover:text-[hsl(var(--text-primary))]
                hover:bg-[hsl(var(--surface))]
                rounded
                transition-colors
                duration-fast
                focus:outline-hidden
                focus-visible:ring-2
                focus-visible:ring-[hsl(var(--ring))]
              "
            >
              Close
            </button>
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}
