import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { apiWrapper } from '@/tests/renderWithApi';

import { anchorFixture, commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { bufferOf, fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { explorerFileFixture, failed, ok, ROOT } from '../../__tests__/fixtures';
import { SUGGESTION_MOVED } from '../../model/applySuggestion';
import { registerColumnFlush } from '../../stores/editViewStore';
import { useApplySuggestion } from '../useApplySuggestion';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const PATH = 'src/a.rs';
const FILE = 'let a = 1;\nlet b = 2;\nlet c = 3;\n';
const toasts = () => useToastStore.getState().toasts;
const lastToast = () => toasts()[0];

/** Accepting a draft, for the tests that only ask whether it was. */
const accepting = vi.fn().mockResolvedValue(ok(null));

const onDisk = (text: string, over: Partial<Wire.ExplorerFileDto> = {}) => explorerFileFixture(text, PATH, over);

const discussion = (over: Partial<Wire.DiscussionDto> = {}) =>
  discussionFixture({ anchor: anchorFixture({ path: PATH, startLine: 2, lineCount: 1 }), quoted: ['let b = 2;'], ...over });
const suggesting = (over: Partial<Wire.CommentDto> = {}) => commentFixture({ suggestion: 'let b = 20;', ...over });

function mount(comment: Wire.CommentDto = suggesting(), api: Parameters<typeof apiWrapper>[0] = {}) {
  const explorerReadFile = api.explorerReadFile ?? vi.fn().mockResolvedValue(ok(onDisk(FILE)));
  const view = renderHook(() => useApplySuggestion({ root: ROOT, reviewId: 'r1', discussion: discussion(), comment }), {
    wrapper: apiWrapper({ explorerReadFile, ...api }),
  });
  return { ...view, explorerReadFile: explorerReadFile as ReturnType<typeof vi.fn> };
}

beforeEach(() => {
  accepting.mockClear();
  resetFileEdit();
  useToastStore.setState({ toasts: [] });
  fileOnDisk(ROOT, PATH, FILE);
});

describe('applying a suggestion', () => {
  it('reads the file now, puts the suggestion in it, saves against the fingerprint of what was read, and offers to take it back', async () => {
    const { result, explorerReadFile } = mount();
    act(() => result.current.apply());
    await waitFor(() => expect(fileEdit.saves).toHaveLength(1));
    expect(explorerReadFile).toHaveBeenCalledWith(ROOT, PATH);
    // Against the fingerprint of what was read, so a file that moved since is a conflict and not something written over.
    expect(fileEdit.saves[0]).toEqual({ root: ROOT, path: PATH, text: 'let a = 1;\nlet b = 20;\nlet c = 3;\n', from: 'fp-0' });
    await waitFor(() => expect(lastToast()).toMatchObject({ type: 'success', title: 'Applied the suggestion', action: { label: 'Undo' } }));
    // Saved: the buffer is the file as it now is, with nothing waiting in it.
    expect(bufferOf(ROOT, PATH)).toMatchObject({ baseFingerprint: 'fp-1', draft: null });
    await waitFor(() => expect(result.current.working).toBe(false));
  });

  it('saves the text from before, against the new fingerprint, when the reader takes it back', async () => {
    const { result } = mount();
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()?.title).toBe('Applied the suggestion'));
    await act(async () => lastToast()?.action?.onClick());
    await waitFor(() => expect(fileEdit.saves).toHaveLength(2));
    expect(fileEdit.saves[1]).toEqual({ root: ROOT, path: PATH, text: FILE, from: 'fp-1' });
    await waitFor(() => expect(lastToast()).toMatchObject({ type: 'success', title: 'Took the suggestion back' }));
    expect(bufferOf(ROOT, PATH)).toMatchObject({ baseFingerprint: 'fp-2', draft: null });
  });

  it('puts an empty suggestion in as the lines going', async () => {
    const { result } = mount(suggesting({ suggestion: '' }));
    act(() => result.current.apply());
    await waitFor(() => expect(fileEdit.saves).toHaveLength(1));
    expect(fileEdit.saves[0]?.text).toBe('let a = 1;\nlet c = 3;\n');
  });

  it('says the lines moved, and writes nothing, when the file no longer reads there as the comment recorded', async () => {
    const { result } = mount(suggesting(), { explorerReadFile: vi.fn().mockResolvedValue(ok(onDisk('let a = 1;\nlet b = 9;\n'))) });
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()).toMatchObject({ type: 'warning', title: "Couldn't apply the suggestion", message: SUGGESTION_MOVED }));
    expect(fileEdit.saves).toEqual([]);
    await waitFor(() => expect(result.current.working).toBe(false));
  });

  it('says so when the file already reads as the suggestion has it', async () => {
    const { result } = mount(suggesting({ suggestion: 'let b = 2;' }));
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()).toMatchObject({ type: 'info', title: 'The file already reads that way' }));
    expect(fileEdit.saves).toEqual([]);
  });

  it('writes nothing over a file with unsaved edits, and says so', async () => {
    act(() => typedInto(ROOT, PATH, 'typed\n'));
    const { result } = mount();
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()).toMatchObject({ title: 'This file has unsaved edits' }));
    expect(fileEdit.saves).toEqual([]);
  });

  it('counts what an Edit-mode column has not handed to the buffer yet as unsaved', async () => {
    const unregister = registerColumnFlush(() => typedInto(ROOT, PATH, 'typed a moment ago\n'));
    try {
      const { result } = mount();
      act(() => result.current.apply());
      await waitFor(() => expect(lastToast()).toMatchObject({ title: 'This file has unsaved edits' }));
      expect(fileEdit.saves).toEqual([]);
    } finally {
      unregister();
    }
  });

  it('takes nothing back over what was typed since it went in, and says so', async () => {
    const { result } = mount();
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()?.title).toBe('Applied the suggestion'));
    const undo = lastToast()?.action?.onClick;
    act(() => typedInto(ROOT, PATH, 'typed after\n'));
    await act(async () => undo?.());
    await waitFor(() => expect(lastToast()).toMatchObject({ title: 'This file has unsaved edits', message: 'Save or discard them, then undo the suggestion.' }));
    expect(fileEdit.saves).toHaveLength(1);
  });

  it('says why a file that cannot be edited is not', async () => {
    const { result } = mount(suggesting(), { explorerReadFile: vi.fn().mockResolvedValue(ok(onDisk('x', { text: null, binary: true, fingerprint: null }))) });
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()).toMatchObject({ title: "This file can't be edited", message: "Binary files can't be edited." }));
    expect(fileEdit.saves).toEqual([]);
  });

  it('says why when the file cannot be read at all', async () => {
    const { result } = mount(suggesting(), { explorerReadFile: vi.fn().mockResolvedValue(failed('No such file')) });
    act(() => result.current.apply());
    await waitFor(() => expect(lastToast()).toMatchObject({ type: 'error', title: "Couldn't apply the suggestion", message: 'No such file' }));
    await waitFor(() => expect(result.current.working).toBe(false));
  });

  it('leaves no unsaved text behind when the reader cancels the save', async () => {
    fileEdit.saveAnswer = { kind: 'cancelled' };
    const { result } = mount();
    act(() => result.current.apply());
    await waitFor(() => expect(fileEdit.saves).toHaveLength(1));
    await waitFor(() => expect(result.current.working).toBe(false));
    expect(bufferOf(ROOT, PATH)?.draft ?? null).toBeNull();
    expect(toasts().filter((toast) => toast.type === 'success')).toEqual([]);
  });
});

describe('applying a draft the model wrote', () => {
  it('puts it in the file first, and then accepts it by the path that accepts drafts', async () => {
    let savedBefore = -1;
    const gitReviewAcceptDrafts = vi.fn(async () => {
      savedBefore = fileEdit.saves.length;
      return ok(null);
    });
    const { result } = mount(draftFixture({ suggestion: 'let b = 20;' }), { gitReviewAcceptDrafts });
    act(() => result.current.apply());
    await waitFor(() => expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-draft']));
    expect(savedBefore).toBe(1);
    expect(fileEdit.saves).toHaveLength(1);
    await waitFor(() => expect(result.current.working).toBe(false));
  });

  it('keeps the file as it is written, and tells the reader, when the draft cannot be accepted', async () => {
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(failed('No such draft'));
    const { result } = mount(draftFixture({ suggestion: 'let b = 20;' }), { gitReviewAcceptDrafts });
    act(() => result.current.apply());
    await waitFor(() => expect(gitReviewAcceptDrafts).toHaveBeenCalledOnce());
    await waitFor(() => expect(result.current.working).toBe(false));
    expect(fileEdit.saves).toHaveLength(1);
    expect(toasts().map((toast) => toast.title)).toContain("Couldn't accept the drafts");
    expect(toasts().map((toast) => toast.title)).toContain('Applied the suggestion');
  });

  it.each([
    [
      'the lines moved',
      () =>
        mount(draftFixture({ suggestion: 'let b = 20;' }), {
          gitReviewAcceptDrafts: accepting,
          explorerReadFile: vi.fn().mockResolvedValue(ok(onDisk('let a = 1;\nlet b = 9;\n'))),
        }),
    ],
    [
      'the file already reads that way',
      () => mount(draftFixture({ suggestion: 'let b = 2;' }), { gitReviewAcceptDrafts: accepting }),
    ],
    [
      'the file cannot be edited',
      () =>
        mount(draftFixture({ suggestion: 'let b = 20;' }), {
          gitReviewAcceptDrafts: accepting,
          explorerReadFile: vi.fn().mockResolvedValue(ok(onDisk('x', { text: null, binary: true, fingerprint: null }))),
        }),
    ],
    [
      'the file has unsaved edits',
      () => {
        act(() => typedInto(ROOT, PATH, 'typed\n'));
        return mount(draftFixture({ suggestion: 'let b = 20;' }), { gitReviewAcceptDrafts: accepting });
      },
    ],
    [
      'the reader cancels the save',
      () => {
        fileEdit.saveAnswer = { kind: 'cancelled' };
        return mount(draftFixture({ suggestion: 'let b = 20;' }), { gitReviewAcceptDrafts: accepting });
      },
    ],
  ])('leaves it a draft when %s', async (_why, start) => {
    const { result } = start();
    act(() => result.current.apply());
    await waitFor(() => expect(result.current.working).toBe(false));
    expect(accepting).not.toHaveBeenCalled();
  });
});
