import { create } from 'zustand';

const MS_PER_SECOND = 1000;
export const SECONDS_PER_MINUTE = 60;

/** Minutes of focus without a break after which a break is suggested. */
export const BREAK_SUGGESTION_MINUTES = 90;

export type PresetKey = '30m' | '45m' | '25m' | '5m-break';

export interface TimerPreset {
  key: PresetKey;
  label: string;
  durationSeconds: number;
  isBreak: boolean;
}

const PRESET: Record<PresetKey, TimerPreset> = {
  '30m': { key: '30m', label: '30 min', durationSeconds: 30 * SECONDS_PER_MINUTE, isBreak: false },
  '45m': { key: '45m', label: '45 min', durationSeconds: 45 * SECONDS_PER_MINUTE, isBreak: false },
  '25m': { key: '25m', label: '25 min', durationSeconds: 25 * SECONDS_PER_MINUTE, isBreak: false },
  '5m-break': { key: '5m-break', label: '5 min', durationSeconds: 5 * SECONDS_PER_MINUTE, isBreak: true },
};

/** The lengths the learner can pick, in the order they are offered. */
export const PRESETS: readonly TimerPreset[] = [PRESET['30m'], PRESET['45m'], PRESET['25m'], PRESET['5m-break']];

interface TimerState {
  preset: PresetKey;
  /** Whole seconds left: as of the last tick while the timer runs. */
  remainingSeconds: number;
  /** When the timer runs out, while it runs; `null` while it is paused, not started or finished. */
  endsAt: number | null;
  /** Seconds of focus since the learner last took a break. */
  studiedSeconds: number;
  breakSuggestionDismissed: boolean;
  focusGuard: boolean;
}

interface TimerActions {
  select: (preset: PresetKey) => void;
  /** Starts the timer, or pauses it while it runs; a finished timer starts over. */
  toggle: () => void;
  reset: () => void;
  takeBreak: () => void;
  dismissBreakSuggestion: () => void;
  toggleFocusGuard: () => void;
}

const initialState: TimerState = {
  preset: '30m',
  remainingSeconds: PRESET['30m'].durationSeconds,
  endsAt: null,
  studiedSeconds: 0,
  breakSuggestionDismissed: false,
  focusGuard: false,
};

/** The state once the clock has run to `now`: seconds left, seconds studied, and whether the timer ran out. */
function advanced(state: TimerState, now: number): TimerState {
  if (state.endsAt === null) return state;
  const remainingSeconds = Math.min(
    state.remainingSeconds,
    Math.max(0, Math.ceil((state.endsAt - now) / MS_PER_SECOND)),
  );
  const elapsedSeconds = state.remainingSeconds - remainingSeconds;
  return {
    ...state,
    remainingSeconds,
    studiedSeconds: PRESET[state.preset].isBreak ? state.studiedSeconds : state.studiedSeconds + elapsedSeconds,
    endsAt: remainingSeconds === 0 ? null : state.endsAt,
  };
}

/**
 * The focus timer of the study toolbar. It lives here, not in the toolbar, so
 * it keeps running while the learner moves between the course library and a
 * course. It reads the clock instead of counting ticks, so a window the
 * system throttled still shows the right time.
 */
export const useFocusTimer = create<TimerState & TimerActions>((set) => ({
  ...initialState,
  select: (key) =>
    set((state) => {
      const preset = PRESET[key];
      const { studiedSeconds } = advanced(state, Date.now());
      return {
        preset: key,
        remainingSeconds: preset.durationSeconds,
        endsAt: null,
        // Taking a break starts the count of continuous study over.
        ...(preset.isBreak ? { studiedSeconds: 0, breakSuggestionDismissed: false } : { studiedSeconds }),
      };
    }),
  toggle: () =>
    set((state) => {
      const now = Date.now();
      if (state.endsAt !== null) return { ...advanced(state, now), endsAt: null };
      const remainingSeconds = state.remainingSeconds === 0 ? PRESET[state.preset].durationSeconds : state.remainingSeconds;
      return { remainingSeconds, endsAt: now + remainingSeconds * MS_PER_SECOND };
    }),
  reset: () =>
    set((state) => ({
      studiedSeconds: advanced(state, Date.now()).studiedSeconds,
      remainingSeconds: PRESET[state.preset].durationSeconds,
      endsAt: null,
    })),
  takeBreak: () =>
    set({
      preset: '5m-break',
      remainingSeconds: PRESET['5m-break'].durationSeconds,
      endsAt: Date.now() + PRESET['5m-break'].durationSeconds * MS_PER_SECOND,
      studiedSeconds: 0,
      breakSuggestionDismissed: false,
    }),
  dismissBreakSuggestion: () => set({ breakSuggestionDismissed: true }),
  toggleFocusGuard: () => set((state) => ({ focusGuard: !state.focusGuard })),
}));

// The clock ticks only while the timer runs.
let ticker: number | undefined;
useFocusTimer.subscribe((state) => {
  const running = state.endsAt !== null;
  if (running && ticker === undefined) {
    ticker = window.setInterval(() => useFocusTimer.setState((current) => advanced(current, Date.now())), MS_PER_SECOND);
  } else if (!running && ticker !== undefined) {
    window.clearInterval(ticker);
    ticker = undefined;
  }
});
