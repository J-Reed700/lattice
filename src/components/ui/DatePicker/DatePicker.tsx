import { useId, useRef, useState } from 'react';

import { differenceInCalendarDays, format } from 'date-fns';
import { Calendar, X } from 'lucide-react';
import { DayPicker } from 'react-day-picker';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';

/**
 * DatePicker
 *
 * Purpose: Allow users to select dates with a calendar interface
 *
 * Features:
 * - Calendar in the shared popover, so it works inside a modal dialog. Radix
 *   handles layering, collisions, Escape, outside clicks and focus
 * - Date formatting with date-fns
 * - Keyboard navigation
 * - Clear button for resetting selection
 * - Today button for quick selection
 * - Min/max date constraints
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
  'aria-label'?: string;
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
  'aria-label': ariaLabel = 'Choose date',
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
    <Popover open={isOpen && !disabled} onOpenChange={setIsOpen}>
      <div className={`relative inline-block ${className}`}>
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
              aria-label={ariaLabel}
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
              root: 'select-none',
              months: 'relative flex flex-col space-y-4',
              month: 'space-y-3',
              month_caption: 'relative flex h-7 items-center justify-center',
              caption_label: 'text-sm font-medium text-text-primary',
              nav: 'pointer-events-none absolute inset-x-0 top-0 z-10 flex h-7 items-center justify-between',
              button_previous:
                'pointer-events-auto inline-flex h-7 w-7 items-center justify-center rounded-md bg-transparent p-0 text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40',
              button_next:
                'pointer-events-auto inline-flex h-7 w-7 items-center justify-center rounded-md bg-transparent p-0 text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40',
              chevron: 'h-4 w-4 fill-current',
              month_grid: 'w-full border-collapse',
              weekdays: 'flex',
              weekday: 'w-9 rounded-md text-center font-normal text-ui text-text-secondary',
              weeks: 'mt-1 flex flex-col gap-1',
              week: 'flex w-full',
              day: 'relative h-9 w-9 p-0 text-center text-sm focus-within:relative focus-within:z-20',
              day_button:
                'inline-flex h-9 w-9 items-center justify-center rounded-md p-0 font-normal text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none',
              // Not on the selected day, whose colors these would half override.
              // `:where` adds no specificity, so hover and disabled still win.
              today: '[&:where(:not([data-selected]))>button]:bg-accent-muted [&:where(:not([data-selected]))>button]:font-semibold [&:where(:not([data-selected]))>button]:text-accent',
              selected:
                '[&>button]:bg-accent [&>button]:text-accent-fg [&>button]:hover:bg-accent-hover [&>button]:focus-visible:bg-accent',
              outside: '[&>button]:text-text-muted [&>button]:opacity-50',
              disabled: '[&>button]:text-text-muted [&>button]:opacity-40 [&>button]:cursor-not-allowed',
              hidden: 'invisible',
            }}
          />

          {/* Quick action buttons */}
          <div className="mt-3 flex items-center justify-between gap-2 border-t border-border-subtle pt-3">
            <button
              type="button"
              onClick={handleToday}
              disabled={!todayIsAllowed}
              className="
                disabled:pointer-events-none
                disabled:opacity-50
                rounded
                px-3
                py-1.5
                text-xs
                font-medium
                text-accent
                transition-colors
                duration-fast
                hover:bg-accent-muted
                hover:text-accent-hover
                focus:outline-hidden
                focus-visible:ring-2
                focus-visible:ring-ring
              "
            >
              Today
            </button>
            <button
              type="button"
              onClick={() => setIsOpen(false)}
              className="
                rounded
                px-3
                py-1.5
                text-xs
                font-medium
                text-text-secondary
                transition-colors
                duration-fast
                hover:bg-surface-raised
                hover:text-text-primary
                focus:outline-hidden
                focus-visible:ring-2
                focus-visible:ring-ring
              "
            >
              Close
            </button>
          </div>
        </PopoverContent>
      </div>
    </Popover>
  );
}
