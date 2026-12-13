/**
 * Lightweight stop-hook registry so route-level listeners (`RootLayout`) can
 * stop active read-aloud playback on navigation without pulling the Web Audio
 * player or markdown speech chunker into the initial bundle.
 */
type StopSpeechFn = (sourceId?: string) => void;

let activeStopper: StopSpeechFn | null = null;

export function registerSpeechStopper(stopper: StopSpeechFn): void {
  activeStopper = stopper;
}

export function stopActiveSpeech(sourceId?: string): void {
  activeStopper?.(sourceId);
}
