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
  ShieldAlert,
  ShieldCheck,
} from 'lucide-react';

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
}

function formatSeconds(totalSeconds: number): string {
  const minutes = Math.floor(totalSeconds / SECONDS_PER_MINUTE);
  const seconds = totalSeconds % SECONDS_PER_MINUTE;
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

/** The focus timer with the study-habits checklist, and the learning guide's button where the toolbar has room for it. */
export function StudyHabitsBar({ onSelectFramework, showGuide = true }: StudyHabitsBarProps) {
  const timer = useFocusTimer();
  const running = timer.endsAt !== null;
  const finished = timer.remainingSeconds === 0;
  // A clock that was never started has nothing to read out, so the toolbar shows only its icon.
  const untouched = !running && PRESETS.some((preset) => preset.key === timer.preset && preset.durationSeconds === timer.remainingSeconds);
  const studiedMinutes = Math.floor(timer.studiedSeconds / SECONDS_PER_MINUTE);
  const showBreakSuggestion = studiedMinutes >= BREAK_SUGGESTION_MINUTES && !timer.breakSuggestionDismissed;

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
              running || timer.focusGuard || showBreakSuggestion
                ? 'text-accent'
                : 'text-text-secondary hover:text-text-primary',
            )}
            title="Focus timer & study habits"
            aria-label="Focus timer and study habits"
          >
            <Clock3 className="size-3.5 shrink-0" aria-hidden="true" />
            <span className={untouched ? 'sr-only' : 'font-mono text-xs tabular-nums'}>{formatSeconds(timer.remainingSeconds)}</span>
            {running && <span className="size-1.5 rounded-full bg-accent" aria-hidden="true" />}
            {showBreakSuggestion && <AlertTriangle className="size-3.5 text-warning-fg" aria-hidden="true" />}
          </Button>
        </PopoverTrigger>
        <PopoverContent align="end" className="w-80 space-y-3 p-3.5">
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs font-semibold text-text-primary">Focus timer</span>
            <span className="font-mono text-sm font-semibold tabular-nums text-text-primary">
              {formatSeconds(timer.remainingSeconds)}
            </span>
          </div>
          <div className="grid grid-cols-4 gap-1 rounded-lg border border-border-subtle bg-surface-sunken p-0.5">
            {PRESETS.map((preset) => {
              const isSelected = timer.preset === preset.key;
              return (
                <button
                  key={preset.key}
                  type="button"
                  onClick={() => timer.select(preset.key)}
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
              onClick={timer.toggle}
              aria-label={running ? 'Pause focus timer' : 'Start focus timer'}
            >
              {running ? <><Pause className="size-3" /> Pause</> : <><Play className="size-3" /> Start</>}
            </Button>
            <Button
              size="sm"
              variant="outline"
              onClick={timer.reset}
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
                <Button size="sm" variant="outline" onClick={timer.takeBreak}>
                  <Coffee className="size-3" /> 5-min Break
                </Button>
                <Button size="sm" variant="ghost" onClick={timer.dismissBreakSuggestion}>
                  Dismiss
                </Button>
              </div>
            </div>
          )}
          <div className="flex items-center justify-between gap-2 border-t border-border-subtle pt-2.5">
            <button
              type="button"
              onClick={timer.toggleFocusGuard}
              className={cn(
                'inline-flex h-7 items-center gap-1.5 rounded-md border px-2 text-xs font-medium transition-colors',
                timer.focusGuard
                  ? 'border-success/30 bg-success-muted text-success-fg'
                  : 'border-border-subtle bg-surface text-text-secondary hover:border-border-default hover:text-text-primary',
              )}
            >
              {timer.focusGuard ? <ShieldCheck className="size-3 text-success-fg" /> : <ShieldAlert className="size-3 text-text-muted" />}
              Focus guard
            </button>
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
          {timer.focusGuard && (
            <p className="rounded-md bg-success-muted/35 px-2.5 py-1.5 text-xxs leading-relaxed text-success-fg">
              Single-tasking active: one tab, no notifications, 30–45m focus block.
            </p>
          )}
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
      />
    </div>
  );
}
