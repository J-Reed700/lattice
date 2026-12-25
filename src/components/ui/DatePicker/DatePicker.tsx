import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

import { format } from 'date-fns';
import { Calendar, X } from 'lucide-react';
import { DayPicker } from 'react-day-picker';
import { createPortal } from 'react-dom';

/**
 * DatePicker
 *
 * Purpose: Allow users to select dates with a calendar interface
 *
 * Features:
 * - Portaled calendar popover on click (never clips inside narrow panels)
 * - Date formatting with date-fns
 * - Keyboard navigation & focus restoration on close
 * - Clear button for resetting selection
 * - Today button for quick selection
 * - Min/max date constraints
 * - Click outside to close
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
  'aria-label'?: string;
}

const VIEWPORT_MARGIN = 8;
const POPOVER_OFFSET = 8;
const FALLBACK_POPOVER_WIDTH = 280;
const FALLBACK_POPOVER_HEIGHT = 340;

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
  const [position, setPosition] = useState<{ top: number; left: number }>({ top: 0, left: 0 });
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);

  const closePopover = useCallback((restoreFocus = true) => {
    setIsOpen(false);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  const updatePosition = useCallback(() => {
    const triggerEl = triggerRef.current;
    if (!triggerEl) return;
    const rect = triggerEl.getBoundingClientRect();
    const popoverWidth = popoverRef.current?.offsetWidth || FALLBACK_POPOVER_WIDTH;
    const popoverHeight = popoverRef.current?.offsetHeight || FALLBACK_POPOVER_HEIGHT;
    const maxLeft = Math.max(VIEWPORT_MARGIN, window.innerWidth - popoverWidth - VIEWPORT_MARGIN);
    const left = Math.min(Math.max(VIEWPORT_MARGIN, rect.left), maxLeft);
    const fitsBelow = rect.bottom + POPOVER_OFFSET + popoverHeight <= window.innerHeight - VIEWPORT_MARGIN;
    const fitsAbove = rect.top - POPOVER_OFFSET - popoverHeight >= VIEWPORT_MARGIN;
    const top =
      fitsBelow || !fitsAbove
        ? Math.min(rect.bottom + POPOVER_OFFSET, Math.max(VIEWPORT_MARGIN, window.innerHeight - popoverHeight - VIEWPORT_MARGIN))
        : Math.max(VIEWPORT_MARGIN, rect.top - POPOVER_OFFSET - popoverHeight);
    setPosition({ top, left });
  }, []);

  useLayoutEffect(() => {
    if (!isOpen) return;
    updatePosition();
    window.addEventListener('resize', updatePosition);
    window.addEventListener('scroll', updatePosition, true);
    return () => {
      window.removeEventListener('resize', updatePosition);
      window.removeEventListener('scroll', updatePosition, true);
    };
  }, [isOpen, updatePosition]);

  // Close popover when clicking outside both trigger container and portaled dialog
  useEffect(() => {
    const handleClickOutside = (event: MouseEvent) => {
      if (!(event.target instanceof Node)) return;
      const inTrigger = containerRef.current?.contains(event.target) ?? false;
      const inPopover = popoverRef.current?.contains(event.target) ?? false;
      if (!inTrigger && !inPopover) {
        closePopover(false);
      }
    };

    if (isOpen) {
      document.addEventListener('mousedown', handleClickOutside);
      return () => {
        document.removeEventListener('mousedown', handleClickOutside);
      };
    }
  }, [isOpen, closePopover]);

  // Close on Escape key and restore focus to trigger
  useEffect(() => {
    const handleEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closePopover(true);
      }
    };

    if (isOpen) {
      document.addEventListener('keydown', handleEscape);
      return () => {
        document.removeEventListener('keydown', handleEscape);
      };
    }
  }, [isOpen, closePopover]);

  const handleSelect = (date: Date | undefined) => {
    onSelect(date);
    closePopover(true);
  };

  const handleClear = (e: React.MouseEvent) => {
    e.stopPropagation();
    onSelect(undefined);
  };

  const handleToday = () => {
    onSelect(new Date());
    closePopover(true);
  };

  const displayValue = selected ? format(selected, dateFormat) : placeholder;

  const popoverContent = isOpen ? (
    <div
      ref={popoverRef}
      style={{ position: 'fixed', top: position.top, left: position.left }}
      className="
        z-60
        bg-surface-overlay
        border
        border-border-subtle
        rounded-xl
        shadow-lg
        p-3
        text-text-primary
        animate-in
        fade-in-0
        zoom-in-95
      "
      role="dialog"
      aria-label="Date picker calendar"
    >
      <DayPicker
        mode="single"
        selected={selected}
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
          today: '[&>button]:bg-accent-muted [&>button]:font-semibold [&>button]:text-accent',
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
          className="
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
          onClick={() => closePopover(true)}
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
    </div>
  ) : null;

  return (
    <div className={`relative inline-block ${className}`} ref={containerRef}>
      {/* Input trigger */}
      <div className="relative flex w-full items-center">
        <button
          ref={triggerRef}
          type="button"
          onClick={() => !disabled && setIsOpen((open) => !open)}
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
          aria-haspopup="dialog"
          aria-expanded={isOpen}
          aria-label={ariaLabel}
        >
          <span className="flex min-w-0 items-center gap-2">
            <Calendar className="h-4 w-4 shrink-0 text-text-secondary" strokeWidth={1.75} />
            <span className={`truncate ${selected ? 'text-text-primary' : 'text-text-secondary'}`}>
              {displayValue}
            </span>
          </span>
        </button>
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

      {/* Portaled calendar popover */}
      {popoverContent && createPortal(popoverContent, document.body)}
    </div>
  );
}
