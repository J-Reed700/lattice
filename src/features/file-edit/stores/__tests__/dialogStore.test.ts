import { beforeEach, describe, expect, it, vi } from 'vitest';

import { askConflict, askUnsaved, useDialogStore } from '../dialogStore';

beforeEach(() => useDialogStore.setState({ requests: [] }));

const requests = () => useDialogStore.getState().requests;

describe('asking about a conflict', () => {
  it('waits for the answer, which the dialog gives by resolving the request', async () => {
    const asked = askConflict({ root: '/r', path: 'a.rs', mine: 'mine', disk: { text: 'disk', fingerprint: 'f' } });
    expect(requests()).toHaveLength(1);
    const [request] = requests();
    expect(request).toMatchObject({ kind: 'conflict', root: '/r', path: 'a.rs', mine: 'mine', disk: { text: 'disk', fingerprint: 'f' } });

    if (request?.kind === 'conflict') request.resolve({ kind: 'keep-mine' });

    await expect(asked).resolves.toEqual({ kind: 'keep-mine' });
  });
});

describe('asking about unsaved work', () => {
  it('is fine at once when none of the files has any', async () => {
    const hasUnsaved = vi.fn(() => false);

    await expect(askUnsaved('/r', ['a.rs', 'b.rs'], hasUnsaved)).resolves.toBe(true);
    await expect(askUnsaved('/r', [], hasUnsaved)).resolves.toBe(true);

    expect(requests()).toEqual([]);
  });

  it('names only the files that have some, and settles when the person chooses', async () => {
    const asked = askUnsaved('/r', ['a.rs', 'b.rs', 'c.rs'], (path) => path !== 'b.rs');
    const [request] = requests();
    expect(request).toMatchObject({ kind: 'unsaved', root: '/r', paths: ['a.rs', 'c.rs'] });

    if (request?.kind === 'unsaved') request.resolve(false);

    await expect(asked).resolves.toBe(false);
  });

  it('queues questions, the newest last', () => {
    void askUnsaved('/r', ['a.rs'], () => true);
    void askConflict({ root: '/r', path: 'a.rs', mine: '', disk: { text: '', fingerprint: 'f' } });

    expect(requests().map((request) => request.kind)).toEqual(['unsaved', 'conflict']);
    const [first] = requests();
    if (first) useDialogStore.getState().close(first.id);
    expect(requests().map((request) => request.kind)).toEqual(['conflict']);
  });
});
