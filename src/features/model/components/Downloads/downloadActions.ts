import type { DownloadState } from '@/types/downloads';

/**
 * The subset of `useDownloadActions` a row needs. Passing the actions in
 * (rather than calling the hook per row) keeps a drawer full of rows from
 * creating dozens of identical callback sets.
 */
export interface DownloadRowActions {
  pauseDownload: (id: string) => Promise<void>;
  resumeDownload: (id: string) => Promise<void>;
  cancelDownload: (id: string) => Promise<void>;
  retryDownload: (id: string) => Promise<void>;
  removeDownload: (id: string) => Promise<void>;
}

export type DownloadVerb = 'pause' | 'resume' | 'retry' | 'cancel' | 'remove';

/** The states each action applies to, in the order a model's files are taken: a queued
 *  file is stopped before a running one, or stopping that would start it. */
const APPLIES_TO: Record<DownloadVerb, readonly DownloadState[]> = {
  pause: ['Pending', 'Downloading'],
  resume: ['Paused'],
  retry: ['Failed', 'Cancelled'],
  cancel: ['Pending', 'Paused', 'Downloading'],
  remove: ['Completed', 'Failed', 'Cancelled'],
};

export const canApply = (verb: DownloadVerb, state: DownloadState): boolean => APPLIES_TO[verb].includes(state);

const VERBS = Object.keys(APPLIES_TO) as DownloadVerb[];

/** What can be done to a download. A model with files still to come is cancelled before it is removed. */
export function verbsFor(states: readonly DownloadState[]): DownloadVerb[] {
  return VERBS.filter((verb) =>
    verb === 'remove' ? states.every((state) => canApply(verb, state)) : states.some((state) => canApply(verb, state))
  );
}

/** The files an action applies to, in the order to take them. */
export function targetsOf<T extends { state: DownloadState }>(verb: DownloadVerb, files: readonly T[]): T[] {
  return APPLIES_TO[verb].flatMap((state) => files.filter((file) => file.state === state));
}

export function actionFor(verb: DownloadVerb, actions: DownloadRowActions): (id: string) => Promise<void> {
  return {
    pause: actions.pauseDownload,
    resume: actions.resumeDownload,
    retry: actions.retryDownload,
    cancel: actions.cancelDownload,
    remove: actions.removeDownload,
  }[verb];
}
