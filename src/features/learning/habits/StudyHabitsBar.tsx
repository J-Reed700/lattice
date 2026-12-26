import { useState } from 'react';

import {
  AlertTriangle,
  Clock3,
  Coffee,
  GraduationCap,
  Heart,
  Pause,
  Play,
  RotateCcw,
} from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { cn } from '@/lib/utils';

import { BREAK_SUGGESTION_MINUTES, PRESETS, SECONDS_PER_MINUTE, useFocusTimer } from './focusTimer';
import { RetentionFrameworksModal } from './RetentionFrameworksModal';
import { useHabitChecklist } from './useHabitChecklist';

import type { FrameworkAction } from './types';

export type { FrameworkAction };

export interface StudyHabitsBarProps {
  onSelectFramework?: (action: FrameworkAction) => void;
  /** Whether the guide has its own button here. A toolbar that offers the guide in its menu turns it off. */
  showGuide?: boolean;
  hasActiveCourse?: boolean;
}

function formatSeconds(totalSeconds: number): string {
  const minutes = Math.floor(totalSeconds / SECONDS_PER_MINUTE);
  const seconds = totalSeconds % SECONDS_PER_MINUTE;
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

/** Isolated 1Hz leaf so ticking seconds never re-render the bar, popover, or modal. */
function FocusTimerTriggerCountdown() {
  const { remainingSeconds, untouched } = useFocusTimer(useShallow((state) => ({
    remainingSeconds: state.remainingSeconds,
    // A clock that was never started has nothing to read out, so the toolbar shows only its icon.
    untouched: state.endsAt === null && PRESETS.some(
      (preset) => preset.key === state.preset && preset.durationSeconds === state.remainingSeconds,
    ),
  })));
  return (
    <span className={untouched ? 'sr-only' : 'font-mono text-xs tabular-nums'}>
      {formatSeconds(remainingSeconds)}
    </span>
  );
}

/** Isolated 1Hz leaf inside the open popover. */
function FocusTimerPopoverCountdown() {
  const remainingSeconds = useFocusTimer((state) => state.remainingSeconds);
  return (
    <span className="font-mono text-sm font-semibold tabular-nums text-text-primary">
      {formatSeconds(remainingSeconds)}
    </span>
  );
}

/** The focus timer with the study-habits checklist, and the learning guide's button where the toolbar has room for it. */
export function StudyHabitsBar({ onSelectFramework, showGuide = true, hasActiveCourse = true }: StudyHabitsBarProps) {
  const {
    running,
    finished,
    preset: activePreset,
    studiedMinutes,
    showBreakSuggestion,
    select,
    toggle,
    reset,
    takeBreak,
    dismissBreakSuggestion,
  } = useFocusTimer(useShallow((state) => {
    const minutes = Math.floor(state.studiedSeconds / SECONDS_PER_MINUTE);
    return {
      running: state.endsAt !== null,
      finished: state.remainingSeconds === 0,
      preset: state.preset,
      studiedMinutes: minutes,
      showBreakSuggestion: minutes >= BREAK_SUGGESTION_MINUTES && !state.breakSuggestionDismissed,
      select: state.select,
      toggle: state.toggle,
      reset: state.reset,
      takeBreak: state.takeBreak,
      dismissBreakSuggestion: state.dismissBreakSuggestion,
    };
  }));

  // Modal control
  const [isModalOpen, setIsModalOpen] = useState<boolean>(false);
  const [modalTab, setModalTab] = useState<'frameworks' | 'habits'>('frameworks');

  const { completedCount, totalCount } = useHabitChecklist();

  const openFrameworksModal = (tab: 'frameworks' | 'habits') => {
    setModalTab(tab);
    setIsModalOpen(true);
  };

  return (
    <div className="inline-flex items-center gap-1">
      {finished && <span role="status" className="sr-only">Focus timer finished.</span>}
      <Popover>
        <PopoverTrigger asChild>
          <Button
            size="sm"
            variant="ghost"
            className={cn(
              'h-8 gap-1.5 px-2 text-xs font-medium',
              running || showBreakSuggestion
                ? 'text-accent'
                : 'text-text-secondary hover:text-text-primary',
            )}
            title="Focus timer & study habits"
            aria-label="Focus timer and study habits"
          >
            <Clock3 className="size-3.5 shrink-0" aria-hidden="true" />
            <FocusTimerTriggerCountdown />
            {running && <span className="size-1.5 rounded-full bg-accent" aria-hidden="true" />}
            {showBreakSuggestion && <AlertTriangle className="size-3.5 text-warning-fg" aria-hidden="true" />}
          </Button>
        </PopoverTrigger>
        <PopoverContent align="end" className="w-80 space-y-3 p-3.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-text-primary">Focus timer</span>
            <FocusTimerPopoverCountdown />
          </div>
          <div className="grid grid-cols-4 gap-1 rounded-lg border border-border-subtle bg-surface-sunken p-0.5">
            {PRESETS.map((preset) => {
              const isSelected = activePreset === preset.key;
              return (
                <button
                  key={preset.key}
                  type="button"
                  onClick={() => select(preset.key)}
                  className={cn(
                    'rounded-md px-1.5 py-1 text-xxs font-medium transition-colors',
                    isSelected
                      ? 'bg-surface text-text-primary shadow-control'
                      : 'text-text-muted hover:text-text-primary',
                  )}
                >
                  {preset.label}
                </button>
              );
            })}
          </div>
          <div className="flex items-center gap-1.5">
            <Button
              size="sm"
              variant={running ? 'secondary' : 'default'}
              className="flex-1"
              onClick={toggle}
              aria-label={running ? 'Pause focus timer' : 'Start focus timer'}
            >
              {running ? <><Pause className="size-3" /> Pause</> : <><Play className="size-3" /> Start</>}
            </Button>
            <Button
              size="sm"
              variant="outline"
              onClick={reset}
              aria-label="Reset timer"
              title="Reset focus timer"
            >
              <RotateCcw className="size-3" /> Reset
            </Button>
          </div>
          {showBreakSuggestion && (
            <div role="alert" className="rounded-lg border border-warning/30 bg-warning-muted/40 p-2.5 text-xs text-warning-fg">
              <p className="font-semibold">Time for a break ({studiedMinutes}m continuous)</p>
              <div className="mt-2 flex gap-1.5">
                <Button size="sm" variant="outline" onClick={takeBreak}>
                  <Coffee className="size-3" /> 5-min Break
                </Button>
                <Button size="sm" variant="ghost" onClick={dismissBreakSuggestion}>
                  Dismiss
                </Button>
              </div>
            </div>
          )}
          <div className="flex items-center justify-end gap-2 border-t border-border-subtle pt-2.5">
            <button
              type="button"
              onClick={() => openFrameworksModal('habits')}
              className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border-subtle bg-surface px-2 text-xs text-text-secondary transition-colors hover:border-border-default hover:text-text-primary"
            >
              <Heart className="size-3 text-accent" />
              <span>Habits</span>
              <span className="font-mono text-xxs text-text-muted">{completedCount}/{totalCount}</span>
            </button>
          </div>
        </PopoverContent>
      </Popover>

      {showGuide && (
        <Button
          size="sm"
          variant="ghost"
          className="h-8 gap-1.5 px-2 text-xs font-medium text-text-secondary hover:text-text-primary"
          onClick={() => openFrameworksModal('frameworks')}
          aria-label="How to learn so it lasts"
          title="How to learn so it lasts"
        >
          <GraduationCap className="size-3.5" aria-hidden="true" />
          <span className="hidden xl:inline">Guide</span>
        </Button>
      )}

      <RetentionFrameworksModal
        open={isModalOpen}
        onOpenChange={setIsModalOpen}
        initialTab={modalTab}
        onSelectFramework={onSelectFramework}
        hasActiveCourse={hasActiveCourse}
      />
    </div>
  );
}
