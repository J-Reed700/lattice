/**
 * Shared minimalist Settings control wrappers built on `@/components/ui`
 * primitives (`Select`, `Slider`, `NumberStepper`, `Input`).
 */

import { useEffect, useRef, useState } from 'react';

import {
  Input,
  NumberStepper,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Slider,
  type NumberStepperSize,
} from '@/components/ui';
import { cn } from '@/lib/utils';

const EMPTY_SENTINEL = '__lattice_select_empty__';

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export interface SettingsSelectProps {
  id?: string;
  value: string;
  onValueChange: (value: string) => void;
  options: SelectOption[];
  placeholder?: string;
  disabled?: boolean;
  'aria-label'?: string;
  className?: string;
}

/**
 * Radix Select configured for Settings rows (`h-8`, hairline border, clean
 * empty-value mapping since Radix Select items cannot carry an empty string).
 */
export function SettingsSelect({
  id,
  value,
  onValueChange,
  options,
  placeholder,
  disabled,
  'aria-label': ariaLabel,
  className,
}: SettingsSelectProps) {
  const encodedValue = value === '' ? EMPTY_SENTINEL : value;
  const hasMatchingOption = options.some((option) => option.value === value);

  return (
    <Select
      value={hasMatchingOption ? encodedValue : undefined}
      onValueChange={(next) => onValueChange(next === EMPTY_SENTINEL ? '' : next)}
      disabled={disabled}
    >
      <SelectTrigger
        id={id}
        aria-label={ariaLabel}
        className={cn('w-full', className)}
      >
        <SelectValue placeholder={placeholder} />
      </SelectTrigger>
      <SelectContent>
        {options.map((option) => (
          <SelectItem
            key={option.value === '' ? EMPTY_SENTINEL : option.value}
            value={option.value === '' ? EMPTY_SENTINEL : option.value}
            disabled={option.disabled}
          >
            {option.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

export interface NumericSettingSpec {
  min?: number;
  max?: number;
  step?: number;
  integer?: boolean;
  decimals?: number;
}

export function normalizeNumericSetting(
  raw: number,
  { min, max, step, integer, decimals }: NumericSettingSpec,
): number {
  let next = raw;
  if (min !== undefined && next < min) next = min;
  if (max !== undefined && next > max) next = max;
  const isInteger = integer ?? (step !== undefined && step >= 1);
  if (isInteger) {
    next = Math.round(next);
  } else if (decimals !== undefined) {
    next = Number(next.toFixed(decimals));
  }
  return Object.is(next, -0) ? 0 : next;
}

function resolveTypedNumber(raw: string | null, fallback: number): number {
  if (raw === null) return fallback;
  const trimmed = raw.trim();
  if (trimmed === '') return fallback;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? parsed : fallback;
}

export interface SettingsNumberFieldProps extends NumericSettingSpec {
  id?: string;
  value: number;
  disabled?: boolean;
  prefix?: string;
  suffix?: string;
  size?: NumberStepperSize;
  'aria-label'?: string;
  className?: string;
  inputClassName?: string;
  /** Called live while editing (typing or stepping) so parent drafts stay in sync. */
  onDraftChange?: (value: number) => void;
  /** Called once when the user commits (blur, Enter, step button, or arrow key). */
  onCommit: (value: number) => void;
}

/**
 * Precision `NumberStepper` tailored for persisted Settings fields:
 * - Typing updates draft state without spamming backend saves.
 * - Blur, Enter, +/- buttons, and Arrow/Home/End keys commit cleanly once.
 */
export function SettingsNumberField({
  id,
  value,
  min,
  max,
  step = 1,
  integer,
  decimals,
  disabled = false,
  prefix,
  suffix,
  size = 'md',
  'aria-label': ariaLabel,
  className,
  inputClassName,
  onDraftChange,
  onCommit,
}: SettingsNumberFieldProps) {
  const isInteger = integer ?? step >= 1;
  const spec: NumericSettingSpec = { min, max, step, integer: isInteger, decimals };
  const latestRef = useRef<number>(value);
  const isTypingRef = useRef(false);
  const dirtyRef = useRef(false);
  const rawInputRef = useRef<string | null>(null);

  useEffect(() => {
    latestRef.current = value;
  }, [value]);

  const commitValue = (candidate: number) => {
    const normalized = normalizeNumericSetting(candidate, spec);
    latestRef.current = normalized;
    dirtyRef.current = false;
    rawInputRef.current = null;
    onDraftChange?.(normalized);
    onCommit(normalized);
  };

  const clearTypingState = () => {
    isTypingRef.current = false;
    dirtyRef.current = false;
    rawInputRef.current = null;
  };

  return (
    <div
      className={cn('inline-flex', className)}
      onMouseDownCapture={(event) => {
        if (event.target instanceof Element && event.target.closest('button')) {
          clearTypingState();
        }
      }}
      onClickCapture={(event) => {
        if (event.target instanceof Element && event.target.closest('button')) {
          clearTypingState();
        }
      }}
      onChangeCapture={(event) => {
        if (event.target instanceof HTMLInputElement) {
          isTypingRef.current = true;
          dirtyRef.current = true;
          rawInputRef.current = event.target.value;
        }
      }}
      onKeyDownCapture={(event) => {
        if (
          event.key === 'ArrowUp' ||
          event.key === 'ArrowDown' ||
          event.key === 'PageUp' ||
          event.key === 'PageDown' ||
          event.key === 'Home' ||
          event.key === 'End'
        ) {
          clearTypingState();
        }
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter') {
          isTypingRef.current = false;
          commitValue(resolveTypedNumber(rawInputRef.current, latestRef.current));
        }
      }}
      onBlur={() => {
        isTypingRef.current = false;
        if (dirtyRef.current || rawInputRef.current !== null) {
          commitValue(resolveTypedNumber(rawInputRef.current, latestRef.current));
        } else {
          // Even an untouched blur notifies callers that rely on blur-to-settle
          // (callers compare against stored values to avoid no-op writes).
          onCommit(normalizeNumericSetting(latestRef.current, spec));
        }
      }}
    >
      <NumberStepper
        id={id}
        value={value}
        min={min}
        max={max}
        step={step}
        size={size}
        disabled={disabled}
        prefix={prefix}
        suffix={suffix}
        aria-label={ariaLabel}
        inputClassName={inputClassName}
        onValueChange={(next) => {
          const normalized = normalizeNumericSetting(next, spec);
          latestRef.current = normalized;
          onDraftChange?.(normalized);
          if (!isTypingRef.current) {
            dirtyRef.current = false;
            rawInputRef.current = null;
            onCommit(normalized);
          }
        }}
      />
    </div>
  );
}

export interface SettingsNullableNumberFieldProps extends NumericSettingSpec {
  id?: string;
  value: number | null;
  disabled?: boolean;
  placeholder?: string;
  'aria-label'?: string;
  className?: string;
  /** True while the parent has unlocked an empty field before the first keystroke. */
  pendingEmpty?: boolean;
  onDraftChange?: (value: number | null) => void;
  onCommit: (value: number | null) => void;
}

/**
 * Numeric Settings input that allows `null` (blank = "use automatic / model default"),
 * normalizing committed values through {@link normalizeNumericSetting}.
 */
export function SettingsNullableNumberField({
  id,
  value,
  min,
  max,
  step = 1,
  integer = true,
  decimals,
  disabled = false,
  placeholder,
  'aria-label': ariaLabel,
  className,
  pendingEmpty = false,
  onDraftChange,
  onCommit,
}: SettingsNullableNumberFieldProps) {
  const [entry, setEntry] = useState<string | null>(null);
  const spec: NumericSettingSpec = { min, max, step, integer, decimals };

  const commit = () => {
    const raw = entry ?? (pendingEmpty || value === null ? '' : String(value));
    setEntry(null);
    const trimmed = raw.trim();
    if (trimmed === '') {
      onCommit(null);
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) {
      onCommit(value);
      return;
    }
    const normalized = normalizeNumericSetting(parsed, spec);
    onDraftChange?.(normalized);
    onCommit(normalized);
  };

  const displayed = entry ?? (value === null ? '' : String(value));

  return (
    <Input
      id={id}
      type="number"
      min={min}
      max={max}
      step={step}
      disabled={disabled}
      placeholder={placeholder}
      aria-label={ariaLabel}
      value={displayed}
      onChange={(event) => {
        const raw = event.target.value;
        setEntry(raw);
        if (!onDraftChange) return;
        const trimmed = raw.trim();
        if (trimmed === '') {
          onDraftChange(null);
          return;
        }
        const parsed = Number(trimmed);
        if (Number.isFinite(parsed)) {
          onDraftChange(integer ? Math.round(parsed) : parsed);
        }
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter') commit();
      }}
      onBlur={commit}
      className={cn('text-right tabular-nums', className)}
    />
  );
}

export interface RangeStepperControlProps extends NumericSettingSpec {
  id: string;
  label: string;
  value: number;
  min: number;
  /** Optional slider upper bound when the stepper allows values above the slider track. */
  sliderMax?: number;
  step: number;
  disabled?: boolean;
  suffix?: string;
  minLabel?: string;
  maxLabel?: string;
  formatValue?: (value: number) => string;
  onDraftChange?: (value: number) => void;
  onCommit: (value: number) => void;
}

/**
 * Paired `Slider` + `NumberStepper` control for bounded numeric settings.
 * Dragging the slider updates the live tabular-nums stepper smoothly and
 * commits once on release; clicking +/- or blurring commits immediately.
 */
export function RangeStepperControl({
  id,
  label,
  value,
  min,
  max,
  sliderMax,
  step,
  integer,
  decimals,
  disabled = false,
  suffix,
  minLabel,
  maxLabel,
  formatValue,
  onDraftChange,
  onCommit,
}: RangeStepperControlProps) {
  const isInteger = integer ?? step >= 1;
  const spec: NumericSettingSpec = { min, max, step, integer: isInteger, decimals };
  const sliderUpper = sliderMax ?? max ?? 1;
  const latestSliderRef = useRef(value);
  const sliderMovedRef = useRef(false);

  useEffect(() => {
    latestSliderRef.current = value;
  }, [value]);

  const commitSliderIfMoved = () => {
    if (!sliderMovedRef.current) return;
    sliderMovedRef.current = false;
    onCommit(normalizeNumericSetting(latestSliderRef.current, spec));
  };

  return (
    <div className="flex w-full items-center gap-3">
      <div className="min-w-[7rem] flex-1">
        <Slider
          value={Math.min(Math.max(value, min), sliderUpper)}
          min={min}
          max={sliderUpper}
          step={step}
          disabled={disabled}
          minLabel={minLabel}
          maxLabel={maxLabel}
          formatValue={formatValue}
          aria-label={`${label} slider`}
          onValueChange={(next) => {
            const normalized = normalizeNumericSetting(next, { min, max: sliderUpper, step, integer: isInteger, decimals });
            latestSliderRef.current = normalized;
            sliderMovedRef.current = true;
            onDraftChange?.(normalized);
          }}
          onPointerUp={commitSliderIfMoved}
          onTouchEnd={commitSliderIfMoved}
          onKeyUp={commitSliderIfMoved}
          onBlur={commitSliderIfMoved}
        />
      </div>
      <SettingsNumberField
        id={id}
        value={value}
        min={min}
        max={max}
        step={step}
        integer={isInteger}
        decimals={decimals}
        disabled={disabled}
        suffix={suffix}
        inputClassName="w-14"
        onDraftChange={onDraftChange}
        onCommit={onCommit}
      />
    </div>
  );
}
