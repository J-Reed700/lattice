import { describe, expect, it, vi } from 'vitest';

import { EventSchemas, EventValidationError, formatValidationError, listenValidated } from '../events';
import { v } from '../eventValidator';

const listenMock = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }));

describe('eventValidator and EventSchemas', () => {
  it('strips unknown keys and preserves optional/nullable semantics', () => {
    const parsed = EventSchemas.Models.WarmupStatus.parse({
      role: 'chat',
      phase: 'ready',
      revision: 3,
      degraded: null,
      extraField: 'ignored',
    });

    expect(parsed).toEqual({
      role: 'chat',
      phase: 'ready',
      revision: 3,
      degraded: null,
    });
    expect('extraField' in parsed).toBe(false);
  });

  it('rejects non-finite numbers and invalid enum values with structured issues', () => {
    const result = EventSchemas.Models.WarmupStatus.safeParse({
      role: 'unknown',
      phase: 'ready',
      revision: Number.POSITIVE_INFINITY,
    });

    expect(result.success).toBe(false);
    if (!result.success) {
      expect(result.error).toBeInstanceOf(EventValidationError);
      expect(result.error.issues.map((issue) => issue.path.join('.'))).toEqual(['role', 'revision']);
      expect(formatValidationError(result.error)).toContain('at role');
      expect(formatValidationError(result.error)).toContain('at revision');
    }
  });

  it('validates discriminated unions and reports matched-variant field errors', () => {
    const valid = EventSchemas.Vault.NoteConflict.safeParse({
      kind: 'setAside',
      id: 'c1',
      noteId: 'n1',
      noteTitle: 'Field notes',
      setAsidePath: '/vault/Field notes.conflict.md',
    });
    expect(valid.success).toBe(true);

    const invalidVariantField = EventSchemas.Vault.NoteConflict.safeParse({
      kind: 'keptCopy',
      id: 'c2',
      noteId: 'n2',
      noteTitle: 'Field notes',
      copyId: 'copy-1',
      // missing copyTitle
    });
    expect(invalidVariantField.success).toBe(false);
    if (!invalidVariantField.success) {
      expect(invalidVariantField.error.issues[0]?.path).toEqual(['copyTitle']);
    }

    const unknownKind = EventSchemas.Vault.NoteConflict.safeParse({ kind: 'other' });
    expect(unknownKind.success).toBe(false);
    if (!unknownKind.success) {
      expect(unknownKind.error.issues[0]?.path).toEqual(['kind']);
    }
  });

  it('validates arrays and reports element indices on failure', () => {
    const schema = v.object({ tags: v.array(v.string()) });
    const bad = schema.safeParse({ tags: ['ok', 42] });
    expect(bad.success).toBe(false);
    if (!bad.success) {
      expect(bad.error.issues[0]?.path).toEqual(['tags', '1']);
    }
  });

  it('delivers valid payloads and routes invalid payloads to onValidationError in listenValidated', async () => {
    let callback!: (event: { payload: unknown }) => void;
    listenMock.mockImplementationOnce(async (_name: string, cb: (event: { payload: unknown }) => void) => {
      callback = cb;
      return () => {};
    });

    const onEvent = vi.fn();
    const onError = vi.fn();
    await listenValidated('vault:note-imported', EventSchemas.Vault.NoteImported, onEvent, onError);

    callback({ payload: { noteId: 'note-7' } });
    expect(onEvent).toHaveBeenCalledWith({ payload: { noteId: 'note-7' } });
    expect(onError).not.toHaveBeenCalled();

    callback({ payload: { noteId: 123 } });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0]?.[0]).toBeInstanceOf(EventValidationError);
  });
});
