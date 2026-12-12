import { EditorState, type Extension } from '@codemirror/state';
import { EditorView, keymap } from '@codemirror/view';
import { vi } from 'vitest';
import { create } from 'zustand';

import type { FileVersion, NotEditable } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';

/**
 * What tests of Review use in place of `@/features/file-edit`, whose own tests
 * cover it: the files that can be read for editing, a buffer for each that
 * behaves as the shared one does, a save that answers as the test says, and an
 * editing extension that does just enough (typeable, ⌘S, a report of the text)
 * to be driven. Use it from a factory:
 * `vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule())`.
 */

interface MockBuffer {
  baseFingerprint: string;
  baseText: string;
  /** The text once it differs from the base; `null` while it matches. */
  draft: string | null;
  /** Counts the times the text under an editor was replaced from outside it. */
  epoch: number;
}

interface MockState {
  /** What reading a file for editing answers, by `root\0path`. */
  reads: Record<string, FileVersion | NotEditable>;
  buffers: Record<string, MockBuffer>;
}

const keyOf = (root: string, path: string): string => `${root}\u0000${path}`;
const lineFeeds = (text: string): string => text.replace(/\r\n?/g, '\n');

/** The mock's files and buffers, as a store so a component that reads them draws again when a test changes them. */
export const useFileEditMock = create<MockState>()(() => ({ reads: {}, buffers: {} }));

type SaveAnswer = { kind: 'saved'; fingerprint: string } | { kind: 'cancelled' };

/** What the tests ask of the mock, and what it was asked. */
export const fileEdit = {
  /**
   * What the next saves answer; a function sees what is saved, and may do what the conflict dialog does to the
   * buffer first. By default the file is written, and the buffer starts from it.
   */
  saveAnswer: null as null | SaveAnswer | ((root: string, path: string, text: string) => SaveAnswer),
  /** What the unsaved-work dialog answers: it is fine to go on. */
  guardAnswer: true,
  saves: [] as Array<{ root: string; path: string; text: string; from?: string }>,
  guards: [] as Array<{ root: string; paths: readonly string[] }>,
  refetch: vi.fn(),
  written: 0,
};

export const resetFileEdit = (): void => {
  useFileEditMock.setState({ reads: {}, buffers: {} }, true);
  fileEdit.saveAnswer = null;
  fileEdit.guardAnswer = true;
  fileEdit.saves.length = 0;
  fileEdit.guards.length = 0;
  fileEdit.refetch.mockClear();
  fileEdit.written = 0;
};

const setBuffer = (root: string, path: string, buffer: MockBuffer | null): void =>
  useFileEditMock.setState((state) => {
    const buffers = { ...state.buffers };
    if (buffer === null) delete buffers[keyOf(root, path)];
    else buffers[keyOf(root, path)] = buffer;
    return { buffers };
  });

const bufferNow = (root: string, path: string): MockBuffer | undefined => useFileEditMock.getState().buffers[keyOf(root, path)];

/** The shared buffer's actions, as it does them. */
const actions = (root: string, path: string) => ({
  start: (version: FileVersion) => {
    const existing = bufferNow(root, path);
    if ((existing?.draft ?? null) !== null) return;
    const baseText = lineFeeds(version.text);
    if (existing?.baseFingerprint === version.fingerprint && existing.baseText === baseText) return;
    setBuffer(root, path, { baseFingerprint: version.fingerprint, baseText, draft: null, epoch: existing?.epoch ?? 0 });
  },
  change: (text: string) => {
    const existing = bufferNow(root, path);
    if (!existing) return;
    const editorText = lineFeeds(text);
    const draft = editorText === existing.baseText ? null : editorText;
    if (draft !== existing.draft) setBuffer(root, path, { ...existing, draft });
  },
  discard: () => {
    const existing = bufferNow(root, path);
    if (existing && existing.draft !== null) setBuffer(root, path, { ...existing, draft: null, epoch: existing.epoch + 1 });
  },
  /** The text was written and is the disk's now; what was typed since stays. */
  saved: (version: { text: string; fingerprint: string }) => {
    const existing = bufferNow(root, path);
    const baseText = lineFeeds(version.text);
    const typed = existing?.draft ?? null;
    setBuffer(root, path, {
      baseFingerprint: version.fingerprint,
      baseText,
      draft: typed !== null && typed !== baseText ? typed : null,
      epoch: existing?.epoch ?? 0,
    });
  },
  /** The disk's text, or a merge, is the file and what the editors show. */
  adopt: (version: { text: string; fingerprint: string }) => {
    setBuffer(root, path, {
      baseFingerprint: version.fingerprint,
      baseText: lineFeeds(version.text),
      draft: null,
      epoch: (bufferNow(root, path)?.epoch ?? 0) + 1,
    });
  },
});

/** A file that can be edited: what is on disk, and its fingerprint. */
export const fileOnDisk = (root: string, path: string, text: string, fingerprint = 'fp-0'): FileVersion => {
  const version: FileVersion = { root, path, text, fingerprint };
  useFileEditMock.setState((state) => ({ reads: { ...state.reads, [keyOf(root, path)]: version } }));
  return version;
};

/** A file that cannot be edited, and the reason the read gives. */
export const fileRefused = (root: string, path: string, reason: string): void => {
  useFileEditMock.setState((state) => ({ reads: { ...state.reads, [keyOf(root, path)]: { reason } } }));
};

/** What the buffer of a file holds, as it is now. */
export const bufferOf = (root: string, path: string): MockBuffer | undefined => bufferNow(root, path);

/** Text the reader has typed and not saved, as if an editor had begun from the file and reported it. */
export const typedInto = (root: string, path: string, draft: string): void => {
  const read = useFileEditMock.getState().reads[keyOf(root, path)];
  const buffer = actions(root, path);
  if (read && 'fingerprint' in read) buffer.start(read);
  buffer.change(draft);
};

/** A save made outside the editor (a suggestion applied): the file is written, and the buffer starts from it with nothing unsaved. */
export const writtenOnDisk = (root: string, path: string, text: string, fingerprint: string): void => {
  fileOnDisk(root, path, text, fingerprint);
  actions(root, path).saved({ text, fingerprint });
};

/** What the dialog does when the reader takes the disk's text, or saves a merge of the two. */
export const adoptedBuffer = (root: string, path: string, text: string, fingerprint: string): void => {
  fileOnDisk(root, path, text, fingerprint);
  actions(root, path).adopt({ text, fingerprint });
};

/** `replaceLines` as the contract says it behaves: lines replaced when they still read as expected, `null` when they moved; empty text removes them. */
export function replaceLines(text: string, startLine: number, lineCount: number, expected: string, replacement: string): string | null {
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  const wanted = expected.replace(/\n$/, '').split('\n');
  const present = lines.slice(startLine - 1, startLine - 1 + lineCount);
  if (startLine < 1 || present.length !== lineCount || present.join('\n') !== wanted.join('\n')) return null;
  lines.splice(startLine - 1, lineCount, ...(replacement === '' ? [] : replacement.replace(/\n$/, '').split('\n')));
  return lines.length === 0 ? '' : `${lines.join('\n')}${text.endsWith('\n') ? '\n' : ''}`;
}

/** Why a file read from a folder cannot be edited, as the shared feature words it. */
export function whyNotEditable(file: Pick<Wire.ExplorerFileDto, 'binary' | 'tooLarge' | 'text' | 'fingerprint'>): string | null {
  if (file.binary) return "Binary files can't be edited.";
  if (file.tooLarge) return 'This file is too large to edit.';
  if (file.text === null) return "This file's text couldn't be read.";
  if (!file.fingerprint) return "This file isn't plain UTF-8 text, so Lattice won't edit it.";
  return null;
}

/** How a file's editor is when it cannot be edited, as the shared extension has it. */
export const readOnlyExtension: Extension = [EditorState.readOnly.of(true), EditorView.editable.of(false)];

/** Editable, ⌘S, and the text reported with each change, as the shared extension is described to do. */
export function editingExtension({ onSave, onChange }: { onSave: () => void; onChange: (text: string) => void }): Extension {
  return [
    EditorState.readOnly.of(false),
    EditorView.editable.of(true),
    EditorView.updateListener.of((update) => {
      if (update.docChanged) onChange(update.state.doc.toString());
    }),
    keymap.of([
      {
        key: 'Mod-s',
        run: () => {
          onSave();
          return true;
        },
      },
    ]),
  ];
}

const isDirty = (buffer: MockBuffer | undefined): boolean => buffer !== undefined && buffer.draft !== null;

export const fileEditModule = () => ({
  useFileForEdit: (root: string | null, path: string | null, enabled: boolean) => {
    const read = useFileEditMock((state) => (root !== null && path !== null ? state.reads[keyOf(root, path)] : undefined));
    return { version: enabled ? read : undefined, isPending: enabled && read === undefined, refetch: fileEdit.refetch };
  },
  useFileBuffer: (root: string, path: string) => {
    const buffer = useFileEditMock((state) => state.buffers[keyOf(root, path)]);
    const { start, change, discard } = actions(root, path);
    return {
      draft: buffer?.draft ?? null,
      dirty: isDirty(buffer),
      baseFingerprint: buffer?.baseFingerprint ?? null,
      text: buffer ? (buffer.draft ?? buffer.baseText) : null,
      epoch: buffer?.epoch ?? 0,
      start,
      change,
      discard,
    };
  },
  useSaveFile: () => ({
    save: async (root: string, path: string, text: string, from?: string): Promise<SaveAnswer> => {
      fileEdit.saves.push({ root, path, text, from });
      const buffer = actions(root, path);
      // A file that is not open for editing is not saved, as in the shared feature.
      if (!bufferNow(root, path)) return { kind: 'cancelled' };
      // A save is of the text given: the buffer takes it first, as the shared feature's does.
      buffer.change(text);
      const answer =
        typeof fileEdit.saveAnswer === 'function'
          ? fileEdit.saveAnswer(root, path, text)
          : (fileEdit.saveAnswer ?? { kind: 'saved' as const, fingerprint: `fp-${++fileEdit.written}` });
      if (answer.kind === 'saved' && typeof fileEdit.saveAnswer !== 'function') {
        // The file is on disk as saved, and the buffer starts from it.
        fileOnDisk(root, path, text, answer.fingerprint);
        buffer.saved({ text, fingerprint: answer.fingerprint });
      }
      return answer;
    },
    saving: () => false,
  }),
  useDirtyPaths: (root: string | null) => {
    const buffers = useFileEditMock((state) => state.buffers);
    return Object.entries(buffers)
      .filter(([key, buffer]) => root !== null && key.startsWith(`${root}\u0000`) && isDirty(buffer))
      .map(([key]) => key.slice((root?.length ?? 0) + 1))
      .sort();
  },
  /** The files under `root` with unsaved work now, for code that is not a component. */
  dirtyPaths: (root: string): string[] =>
    Object.entries(useFileEditMock.getState().buffers)
      .filter(([key, buffer]) => key.startsWith(`${root}\u0000`) && isDirty(buffer))
      .map(([key]) => key.slice(root.length + 1))
      .sort(),
  /** The screens' editors, flushed before a question: the mock has none to hand over. */
  registerEditorFlush: () => () => undefined,
  useUnsavedGuard: () => async (root: string, paths: readonly string[]) => {
    fileEdit.guards.push({ root, paths });
    return fileEdit.guardAnswer;
  },
  editingExtension,
  readOnlyExtension,
  EditToggle: ({ editing, onToggle, disabledReason, dirty }: { editing: boolean; onToggle: () => void; disabledReason?: string | null; dirty?: boolean }) => (
    <button type="button" aria-pressed={editing} disabled={Boolean(disabledReason)} title={disabledReason ?? undefined} onClick={onToggle}>
      {editing ? 'Editing' : 'Edit'}
      {dirty ? ' (unsaved)' : ''}
    </button>
  ),
  FileEditDialogs: () => null,
  replaceLines,
  whyNotEditable,
  isEditable: (version: FileVersion | NotEditable | undefined): version is FileVersion => version !== undefined && !('reason' in version),
});
