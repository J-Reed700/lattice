import { beforeEach, describe, expect, it } from 'vitest';

import { useEditViewStore } from '../editViewStore';

const initial = useEditViewStore.getInitialState();

beforeEach(() => {
  useEditViewStore.setState(initial, true);
});

describe('Edit mode’s state', () => {
  it('starts off, with nothing saved and no file moved', () => {
    const { editing, saved, moved, toggler } = useEditViewStore.getState();
    expect({ editing, saved, moved, toggler }).toEqual({ editing: false, saved: [], moved: [], toggler: null });
  });

  it('begins afresh, and ends by forgetting what happened in it', () => {
    const store = useEditViewStore.getState();
    store.noteSaved('stale.rs');
    store.begin();
    expect(useEditViewStore.getState()).toMatchObject({ editing: true, saved: [], moved: [] });
    store.noteSaved('a.rs');
    store.noteMoved('b.rs', true);
    store.end();
    expect(useEditViewStore.getState()).toMatchObject({ editing: false, saved: [], moved: [] });
  });

  it('notes each file saved once, and forgets them when the round catches up', () => {
    const store = useEditViewStore.getState();
    store.noteSaved('a.rs');
    store.noteSaved('a.rs');
    store.noteSaved('b.rs');
    expect(useEditViewStore.getState().saved).toEqual(['a.rs', 'b.rs']);
    store.clearSaved();
    expect(useEditViewStore.getState().saved).toEqual([]);
  });

  it('notes a file the disk moved on from, and clears it', () => {
    const store = useEditViewStore.getState();
    store.noteMoved('a.rs', true);
    store.noteMoved('a.rs', true);
    store.noteMoved('b.rs', true);
    expect(useEditViewStore.getState().moved).toEqual(['a.rs', 'b.rs']);
    store.noteMoved('a.rs', false);
    store.noteMoved('c.rs', false);
    expect(useEditViewStore.getState().moved).toEqual(['b.rs']);
  });

  it('keeps the page’s toggle for the palette, which is mounted above the page', () => {
    const toggle = () => undefined;
    useEditViewStore.getState().setToggler(toggle);
    expect(useEditViewStore.getState().toggler).toBe(toggle);
    useEditViewStore.getState().end();
    expect(useEditViewStore.getState().toggler).toBe(toggle);
  });
});
