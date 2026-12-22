import { type TransferProgress, transferProgress } from '@/features/model/utils/downloadProgress';
import type { AggregatedDownload, DownloadState, DownloadStatus } from '@/types/downloads';

/** One line of the drawer: a model with several files, or a download on its own. */
export type DownloadEntry =
  | { kind: 'group'; state: DownloadState; files: readonly DownloadStatus[]; group: AggregatedDownload }
  | { kind: 'file'; state: DownloadState; files: readonly DownloadStatus[]; download: DownloadStatus };

export type DownloadSectionId = 'attention' | 'progress' | 'paused' | 'history';

export interface DownloadSection {
  id: DownloadSectionId;
  title: string;
  entries: DownloadEntry[];
}

/** The drawer's order: what needs the reader, what is happening, what waits for them, what is over. */
const SECTIONS: ReadonlyArray<{ id: DownloadSectionId; title: string; states: readonly DownloadState[] }> = [
  { id: 'attention', title: 'Needs attention', states: ['Failed'] },
  { id: 'progress', title: 'In progress', states: ['Downloading', 'Pending'] },
  { id: 'paused', title: 'Paused', states: ['Paused'] },
  { id: 'history', title: 'History', states: ['Completed', 'Cancelled'] },
];

const time = (stamp: string | null): number => {
  const parsed = stamp ? Date.parse(stamp) : Number.NaN;
  return Number.isNaN(parsed) ? 0 : parsed;
};

/** When an entry was last something: its latest file to end, or to be asked for. */
const lastTouched = ({ files }: DownloadEntry): number =>
  files.reduce((latest, file) => Math.max(latest, time(file.completed_at ?? file.created_at)), 0);

export function toEntries(aggregated: readonly AggregatedDownload[], standalone: readonly DownloadStatus[]): DownloadEntry[] {
  return [
    ...aggregated.map((group): DownloadEntry => ({ kind: 'group', state: group.state, files: group.downloads, group })),
    ...standalone.map((download): DownloadEntry => ({ kind: 'file', state: download.state, files: [download], download })),
  ];
}

/** Entries by what they ask of the reader; a section with nothing in it is left out. */
export function sectionsOf(entries: readonly DownloadEntry[]): DownloadSection[] {
  return SECTIONS.map(({ id, title, states }) => {
    // By state in the order listed (running before queued); within one, in the order they were asked for.
    const own = states.flatMap((state) => entries.filter((entry) => entry.state === state));
    return { id, title, entries: id === 'history' ? own.sort((a, b) => lastTouched(b) - lastTouched(a)) : own };
  }).filter((section) => section.entries.length > 0);
}

/** How far a set of entries has come. Its cancelled files are not coming, so they are not waited for. */
export function progressOf(entries: readonly DownloadEntry[]): TransferProgress {
  return transferProgress(entries.flatMap((entry) => entry.files.filter((file) => file.state !== 'Cancelled')));
}
