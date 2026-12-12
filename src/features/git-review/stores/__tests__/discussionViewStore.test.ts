import { beforeEach, describe, expect, it } from 'vitest';

import { DISCUSSION_VIEW_STORAGE_KEY, useDiscussionViewStore } from '../discussionViewStore';

const initial = useDiscussionViewStore.getInitialState();
const target = { path: 'src/a.rs', side: 'head' as const, startLine: 3, lineCount: 2 };

beforeEach(() => {
  localStorage.clear();
  useDiscussionViewStore.setState(initial, true);
});

describe('folds and bands', () => {
  it('remember what the reader folded or opened, by discussion and by column', () => {
    const { setFold, setBand } = useDiscussionViewStore.getState();
    setFold('d1', false);
    setFold('d2', true);
    setBand('src/a.rs', true);
    expect(useDiscussionViewStore.getState()).toMatchObject({
      folds: { d1: false, d2: true },
      bands: { 'src/a.rs': true },
    });
  });

  it('keep the same state object when nothing changes', () => {
    useDiscussionViewStore.getState().setFold('d1', true);
    const before = useDiscussionViewStore.getState().folds;
    useDiscussionViewStore.getState().setFold('d1', true);
    expect(useDiscussionViewStore.getState().folds).toBe(before);
  });
});

describe('the composer', () => {
  it('is open on one set of lines at a time, until it is closed', () => {
    const { openComposer, closeComposer } = useDiscussionViewStore.getState();
    openComposer(target);
    expect(useDiscussionViewStore.getState().composer).toEqual(target);
    openComposer({ ...target, startLine: 9 });
    expect(useDiscussionViewStore.getState().composer?.startLine).toBe(9);
    closeComposer();
    expect(useDiscussionViewStore.getState().composer).toBeNull();
  });
});

describe('reveal', () => {
  it('is asked for by a key and cleared only by the block that was shown', () => {
    const { requestReveal, clearReveal } = useDiscussionViewStore.getState();
    requestReveal('d1');
    clearReveal('d2');
    expect(useDiscussionViewStore.getState().reveal).toBe('d1');
    clearReveal('d1');
    expect(useDiscussionViewStore.getState().reveal).toBeNull();
  });
});

describe('the session', () => {
  it('is forgotten for the next review, and Hide resolved is not', () => {
    const state = useDiscussionViewStore.getState();
    state.toggleHideResolved();
    state.setFold('d1', true);
    state.setBand('src/a.rs', true);
    state.openComposer(target);
    state.setFocusedDiscussion('d1');
    state.requestReveal('d1');
    useDiscussionViewStore.getState().resetSession();
    expect(useDiscussionViewStore.getState()).toMatchObject({
      hideResolved: true,
      folds: {},
      bands: {},
      composer: null,
      focusedDiscussion: null,
      reveal: null,
    });
  });
});

describe('Hide resolved', () => {
  it('is kept across a restart, and nothing else is', () => {
    useDiscussionViewStore.getState().toggleHideResolved();
    useDiscussionViewStore.getState().setFold('d1', true);
    const stored = JSON.parse(localStorage.getItem(DISCUSSION_VIEW_STORAGE_KEY) ?? '{}') as { state: Record<string, unknown> };
    expect(stored.state).toEqual({ hideResolved: true });
  });

  it('reads storage as untrusted: only a boolean is taken from it', async () => {
    localStorage.setItem(DISCUSSION_VIEW_STORAGE_KEY, JSON.stringify({ state: { hideResolved: 'yes', folds: { x: true } }, version: 1 }));
    await useDiscussionViewStore.persist.rehydrate();
    expect(useDiscussionViewStore.getState().hideResolved).toBe(false);
    expect(useDiscussionViewStore.getState().folds).toEqual({});
    localStorage.setItem(DISCUSSION_VIEW_STORAGE_KEY, JSON.stringify({ state: { hideResolved: true }, version: 1 }));
    await useDiscussionViewStore.persist.rehydrate();
    expect(useDiscussionViewStore.getState().hideResolved).toBe(true);
  });
});

describe('the composer that suggests', () => {
  it('opens with a suggestion only when asked to, and a new composer forgets the last one’s', () => {
    const { openComposer, closeComposer } = useDiscussionViewStore.getState();
    openComposer(target, true);
    expect(useDiscussionViewStore.getState()).toMatchObject({ composer: target, composerSuggests: true });
    openComposer({ ...target, startLine: 9 });
    expect(useDiscussionViewStore.getState().composerSuggests).toBe(false);
    openComposer(target, true);
    closeComposer();
    expect(useDiscussionViewStore.getState()).toMatchObject({ composer: null, composerSuggests: false });
  });
});

describe('asking a tangent', () => {
  it('is open on one set of lines at a time, until it is closed', () => {
    const { openAsk, closeAsk } = useDiscussionViewStore.getState();
    openAsk(target);
    expect(useDiscussionViewStore.getState().asking).toEqual(target);
    openAsk({ ...target, startLine: 7 });
    expect(useDiscussionViewStore.getState().asking?.startLine).toBe(7);
    closeAsk();
    expect(useDiscussionViewStore.getState().asking).toBeNull();
  });

  it('and the composer take each other’s place, since both float against the same lines', () => {
    const state = useDiscussionViewStore.getState();
    state.openComposer(target);
    state.openAsk(target);
    expect(useDiscussionViewStore.getState()).toMatchObject({ asking: target, composer: null, composerSuggests: false });
    state.openComposer(target, true);
    expect(useDiscussionViewStore.getState()).toMatchObject({ asking: null, composer: target, composerSuggests: true });
  });

  it('keeps the question typed so far when asked again on the same lines, and starts afresh on others or once closed', () => {
    const state = useDiscussionViewStore.getState();
    state.openAsk(target);
    state.setAskDraft('Why is this here?');
    state.openAsk({ ...target });
    expect(useDiscussionViewStore.getState().askDraft).toBe('Why is this here?');
    state.openAsk({ ...target, startLine: 9 });
    expect(useDiscussionViewStore.getState().askDraft).toBe('');
    state.setAskDraft('Another question');
    state.closeAsk();
    expect(useDiscussionViewStore.getState()).toMatchObject({ asking: null, askDraft: '' });
  });

  it('remembers the tangent that was just asked, for its card to take the focus', () => {
    useDiscussionViewStore.getState().setFocusedTangent('t1');
    expect(useDiscussionViewStore.getState().focusedTangent).toBe('t1');
    useDiscussionViewStore.getState().setFocusedTangent(null);
    expect(useDiscussionViewStore.getState().focusedTangent).toBeNull();
  });

  it('is forgotten with the review', () => {
    const state = useDiscussionViewStore.getState();
    state.openAsk(target);
    state.setFocusedTangent('t1');
    state.openComposer(target, true);
    state.resetSession();
    expect(useDiscussionViewStore.getState()).toMatchObject({
      asking: null,
      focusedTangent: null,
      composer: null,
      composerSuggests: false,
    });
  });
});
