import { describe, expect, it } from 'vitest';

import { isMacOS } from '@/config/shortcuts';

import {
  boundReviewKeys,
  CHORD_WINDOW_MS,
  isBound,
  keycaps,
  matchReviewKey,
  REVIEW_KEYMAP,
  shortcutFor,
  type ReviewAction,
} from '../keymap';

const press = (key: string, init: KeyboardEventInit = {}) => new KeyboardEvent('keydown', { key, ...init });
const mod: KeyboardEventInit = isMacOS() ? { metaKey: true } : { ctrlKey: true };
const actionOf = (event: KeyboardEvent, pending: string | null = null) => matchReviewKey(event, pending).action;

/** Every key bound so far, written out here and not read from the table, so the table is held to the design. */
const BOUND_KEYS: Array<[string, KeyboardEventInit, ReviewAction]> = [
  ['l', {}, 'nextColumn'],
  ['ArrowRight', {}, 'nextColumn'],
  ['h', {}, 'prevColumn'],
  ['ArrowLeft', {}, 'prevColumn'],
  ['j', {}, 'nextChange'],
  ['k', {}, 'prevChange'],
  ['J', { shiftKey: true }, 'pageDown'],
  ['K', { shiftKey: true }, 'pageUp'],
  ['v', {}, 'toggleViewed'],
  ['x', {}, 'toggleCollapse'],
  ['[', {}, 'narrower'],
  [']', {}, 'wider'],
  ['s', {}, 'toggleDiffMode'],
  ['w', {}, 'toggleWrap'],
  ['G', { shiftKey: true }, 'lastColumn'],
  ['/', {}, 'filterPath'],
  ['r', {}, 'refresh'],
  ['\\', mod, 'cycleToolbar'],
  // The discussions' step.
  ['n', {}, 'nextDiscussion'],
  ['p', {}, 'prevDiscussion'],
  ['c', {}, 'comment'],
  // The chat's step.
  ['a', {}, 'acceptDraft'],
  ['d', {}, 'dismissDraft'],
  ['j', mod, 'toggleChat'],
  ['L', { ...mod, shiftKey: true }, 'swapChatSide'],
  ['Enter', mod, 'askChat'],
  // The code host's step.
  ['o', {}, 'overview'],
];

/** Listed in the table, bound by a later step. */
const LATER_KEYS: Array<[string, KeyboardEventInit]> = [['Enter', { ...mod, shiftKey: true }]];

describe('the table', () => {
  it('has one entry for each action', () => {
    const everyAction: Record<ReviewAction, true> = {
      nextColumn: true, prevColumn: true, nextChange: true, prevChange: true,
      nextDiscussion: true, prevDiscussion: true, pageDown: true, pageUp: true,
      comment: true, toggleViewed: true, toggleCollapse: true, acceptDraft: true, dismissDraft: true,
      narrower: true, wider: true, toggleDiffMode: true, toggleWrap: true,
      firstColumn: true, lastColumn: true, filterPath: true, refresh: true,
      cycleToolbar: true, toggleChat: true, swapChatSide: true, askChat: true,
      overview: true, submitReview: true,
    };
    expect(REVIEW_KEYMAP.map((entry) => entry.action).sort()).toEqual(Object.keys(everyAction).sort());
  });

  it('says who runs each action and when it arrives', () => {
    for (const entry of REVIEW_KEYMAP) {
      expect(['strip', 'page']).toContain(entry.scope);
      expect(['v1', 'discussions', 'chat', 'forge', 'publish']).toContain(entry.since);
      expect(entry.keys.length).toBeGreaterThan(0);
      expect(entry.label).not.toBe('');
    }
    const pageActions = REVIEW_KEYMAP.filter((entry) => entry.scope === 'page' && isBound(entry)).map((entry) => entry.action);
    expect(pageActions.sort()).toEqual([
      'cycleToolbar',
      'filterPath',
      'overview',
      'refresh',
      'swapChatSide',
      'toggleChat',
      'toggleDiffMode',
      'toggleWrap',
    ]);
  });

  it('binds the first step, the discussions’, the chat’s and the code host’s reading, and not yet its publishing', () => {
    expect(new Set(boundReviewKeys().map((entry) => entry.since))).toEqual(new Set(['v1', 'discussions', 'chat', 'forge']));
    expect(boundReviewKeys().map((entry) => entry.action).sort()).toEqual(
      [...new Set(BOUND_KEYS.map(([, , action]) => action)), 'firstColumn'].sort(),
    );
  });

  it('shows a key in a tooltip only while it does something', () => {
    expect(shortcutFor('toggleWrap')).toBe('w');
    expect(shortcutFor('refresh')).toBe('r');
    expect(shortcutFor('cycleToolbar')).toBe('⌘\\');
    expect(shortcutFor('toggleChat')).toBe('⌘J');
    expect(shortcutFor('comment')).toBe('c');
    expect(shortcutFor('overview')).toBe('o');
    expect(shortcutFor('submitReview')).toBeUndefined();
  });
});

describe('matching a press', () => {
  it.each(BOUND_KEYS)('%s reads as its action', (key, init, action) => {
    expect(matchReviewKey(press(key, init), null)).toEqual({ action, pending: null });
  });

  it.each(LATER_KEYS)('%s does nothing until the step that binds it', (key, init) => {
    expect(matchReviewKey(press(key, init), null)).toEqual({ action: null, pending: null });
  });

  it('takes g g as the first column, and waits after the first g', () => {
    expect(matchReviewKey(press('g'), null)).toEqual({ action: null, pending: 'g' });
    expect(matchReviewKey(press('g'), 'g')).toEqual({ action: 'firstColumn', pending: null });
  });

  it('lets a press that completes nothing start afresh', () => {
    expect(matchReviewKey(press('j'), 'g')).toEqual({ action: 'nextChange', pending: null });
    expect(matchReviewKey(press('q'), 'g')).toEqual({ action: null, pending: null });
    // A second g with nothing pending is the start of a chord again, never the first column.
    expect(matchReviewKey(press('g'), null).action).toBeNull();
  });

  it('keeps a half-pressed chord while a modifier key is held', () => {
    expect(matchReviewKey(press('Shift', { shiftKey: true }), 'g')).toEqual({ action: null, pending: 'g' });
    expect(matchReviewKey(press('Meta', { metaKey: true }), 'g')).toEqual({ action: null, pending: 'g' });
  });

  it('gives a capital G, with Shift, the last column and not the first', () => {
    expect(actionOf(press('G', { shiftKey: true }), 'g')).toBe('lastColumn');
  });

  it('keeps Shift+J for the page and plain j for the change', () => {
    expect(actionOf(press('J', { shiftKey: true }))).toBe('pageDown');
    expect(actionOf(press('j'))).toBe('nextChange');
  });

  it('leaves a letter with the command key held to the app', () => {
    expect(actionOf(press('l', mod))).toBeNull();
    expect(actionOf(press('s', mod))).toBeNull();
    expect(actionOf(press('r', mod))).toBeNull();
  });

  it('leaves an Option press alone', () => {
    expect(actionOf(press('l', { altKey: true }))).toBeNull();
  });

  it('allows 800 ms for a chord', () => {
    expect(CHORD_WINDOW_MS).toBe(800);
  });
});

describe('on other keyboard layouts', () => {
  it('reads a symbol by what it types, whatever Shift, Option or AltGr it takes to type it', () => {
    // German: / is Shift+7; [ and ] are Option+5 and Option+6 on a Mac, AltGr+8 and AltGr+9 elsewhere (AltGr reports as Control with Alt).
    expect(actionOf(press('/', { shiftKey: true, code: 'Digit7' }))).toBe('filterPath');
    expect(actionOf(press('[', { altKey: true, code: 'Digit5' }))).toBe('narrower');
    expect(actionOf(press(']', { altKey: true, code: 'Digit6' }))).toBe('wider');
    expect(actionOf(press('[', { ctrlKey: true, altKey: true, code: 'Digit8' }))).toBe('narrower');
    expect(actionOf(press(']', { ctrlKey: true, altKey: true, code: 'Digit9' }))).toBe('wider');
  });

  it('still leaves a symbol with the command key held to the app', () => {
    expect(actionOf(press('[', { metaKey: true }))).toBeNull();
    expect(actionOf(press(']', { ctrlKey: true }))).toBeNull();
    expect(actionOf(press('/', { metaKey: true }))).toBeNull();
  });

  it('reads a letter by its place on the keyboard where the layout has no Latin letters', () => {
    // Russian: the keys at J, K, L, H, G and Shift+G.
    expect(actionOf(press('о', { code: 'KeyJ' }))).toBe('nextChange');
    expect(actionOf(press('л', { code: 'KeyK' }))).toBe('prevChange');
    expect(actionOf(press('д', { code: 'KeyL' }))).toBe('nextColumn');
    expect(actionOf(press('р', { code: 'KeyH' }))).toBe('prevColumn');
    expect(actionOf(press('О', { code: 'KeyJ', shiftKey: true }))).toBe('pageDown');
    expect(actionOf(press('П', { code: 'KeyG', shiftKey: true }))).toBe('lastColumn');
    expect(matchReviewKey(press('п', { code: 'KeyG' }), null)).toEqual({ action: null, pending: 'g' });
    expect(matchReviewKey(press('п', { code: 'KeyG' }), 'g')).toEqual({ action: 'firstColumn', pending: null });
  });

  it('reads a Latin letter as the layout types it, wherever its key is', () => {
    // Dvorak: the key at QWERTY's J types h.
    expect(actionOf(press('h', { code: 'KeyJ' }))).toBe('prevColumn');
    expect(actionOf(press('j', { code: 'KeyC' }))).toBe('nextChange');
  });

  it('does not take a dead key or a key that is no letter for a letter', () => {
    expect(actionOf(press('Dead', { code: 'KeyJ' }))).toBeNull();
    expect(actionOf(press('7', { code: 'KeyJ' }))).toBeNull();
  });
});

describe('keycaps', () => {
  it('names the command key for the platform', () => {
    expect(keycaps('⌘⇧L', true)).toEqual(['⌘', '⇧', 'L']);
    expect(keycaps('⌘⇧L', false)).toEqual(['Ctrl', 'Shift', 'L']);
    expect(keycaps('⌘\\', false)).toEqual(['Ctrl', '\\']);
  });

  it('shows a chord as its two presses and a plain key as itself', () => {
    expect(keycaps('g g', true)).toEqual(['g', 'g']);
    expect(keycaps('→', false)).toEqual(['→']);
    expect(keycaps('⇧J', false)).toEqual(['Shift', 'J']);
  });
});
