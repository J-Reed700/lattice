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
  ['Enter', { ...mod, shiftKey: true }, 'submitReview'],
  // Handling the change.
  ['=', mod, 'zoomIn'],
  ['+', { ...mod, shiftKey: true }, 'zoomIn'],
  ['-', mod, 'zoomOut'],
  ['0', { ...mod, shiftKey: true }, 'zoomReset'],
  ['z', {}, 'toggleMap'],
  ['≠', { ...mod, altKey: true, code: 'Equal' }, 'textLarger'],
  ['–', { ...mod, altKey: true, code: 'Minus' }, 'textSmaller'],
  ['º', { ...mod, altKey: true, code: 'Digit0' }, 'textReset'],
  ['C', { shiftKey: true }, 'suggestChange'],
  ['t', {}, 'askTangent'],
  ['y', {}, 'copyLink'],
  ['e', {}, 'exploreLines'],
  // Edit mode.
  ['e', mod, 'toggleEdit'],
  ['s', mod, 'saveFile'],
];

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
      zoomIn: true, zoomOut: true, zoomReset: true, toggleMap: true,
      textLarger: true, textSmaller: true, textReset: true,
      suggestChange: true, askTangent: true, copyLink: true, exploreLines: true,
      toggleEdit: true, saveFile: true,
    };
    expect(REVIEW_KEYMAP.map((entry) => entry.action).sort()).toEqual(Object.keys(everyAction).sort());
  });

  it('says who runs each action and when it arrives', () => {
    for (const entry of REVIEW_KEYMAP) {
      expect(['strip', 'page']).toContain(entry.scope);
      expect(['v1', 'discussions', 'chat', 'forge', 'handling', 'edit']).toContain(entry.since);
      expect(entry.keys.length).toBeGreaterThan(0);
      expect(entry.label).not.toBe('');
    }
    const pageActions = REVIEW_KEYMAP.filter((entry) => entry.scope === 'page' && isBound(entry)).map((entry) => entry.action);
    expect(pageActions.sort()).toEqual([
      'cycleToolbar',
      'filterPath',
      'overview',
      'refresh',
      'submitReview',
      'swapChatSide',
      'textLarger',
      'textReset',
      'textSmaller',
      'toggleChat',
      'toggleDiffMode',
      'toggleEdit',
      'toggleMap',
      'toggleWrap',
      'zoomIn',
      'zoomOut',
      'zoomReset',
    ]);
  });

  it('binds the first step, the discussions’, the chat’s, the code host’s, handling the change’s and Edit mode’s', () => {
    expect(new Set(boundReviewKeys().map((entry) => entry.since))).toEqual(
      new Set(['v1', 'discussions', 'chat', 'forge', 'handling', 'edit']),
    );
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
    expect(shortcutFor('submitReview')).toBe('⌘⇧↵');
    expect(shortcutFor('zoomIn')).toBe('⌘=');
    expect(shortcutFor('textSmaller')).toBe('⌥⌘-');
    expect(shortcutFor('suggestChange')).toBe('⇧C');
    expect(shortcutFor('toggleEdit')).toBe('⌘E');
    expect(shortcutFor('saveFile')).toBe('⌘S');
  });
});

describe('matching a press', () => {
  it.each(BOUND_KEYS)('%s reads as its action', (key, init, action) => {
    expect(matchReviewKey(press(key, init), null)).toEqual({ action, pending: null });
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

  it('leaves a letter with the command key held to the app, unless Edit mode has taken it', () => {
    expect(actionOf(press('l', mod))).toBeNull();
    expect(actionOf(press('r', mod))).toBeNull();
    expect(actionOf(press('e', mod))).toBe('toggleEdit');
    expect(actionOf(press('s', mod))).toBe('saveFile');
    // Without the command key they are the plain keys' own: `e` is Explore, and `s` the split.
    expect(actionOf(press('e'))).toBe('exploreLines');
    expect(actionOf(press('s'))).toBe('toggleDiffMode');
    expect(actionOf(press('e', { ...mod, shiftKey: true }))).toBeNull();
  });

  it('leaves an Option press alone', () => {
    expect(actionOf(press('l', { altKey: true }))).toBeNull();
  });

  it('allows 800 ms for a chord', () => {
    expect(CHORD_WINDOW_MS).toBe(800);
  });
});

describe('zoom and code size', () => {
  it('takes ⌘= and ⌘+ as zoom in, with or without the Shift a layout needs for the plus', () => {
    expect(actionOf(press('=', mod))).toBe('zoomIn');
    expect(actionOf(press('+', mod))).toBe('zoomIn');
    expect(actionOf(press('+', { ...mod, shiftKey: true }))).toBe('zoomIn');
  });

  it('leaves ⌘0 to the app, whose Home it is, and takes only ⌘⇧0 as the way back to the strip', () => {
    expect(actionOf(press('0', mod))).toBeNull();
    expect(actionOf(press('0', { ...mod, code: 'Digit0' }))).toBeNull();
    expect(actionOf(press(')', { ...mod, shiftKey: true, code: 'Digit0' }))).toBe('zoomReset');
  });

  it('reads the code size keys by their place, since Option types another symbol on them', () => {
    expect(actionOf(press('≠', { ...mod, altKey: true, code: 'Equal' }))).toBe('textLarger');
    expect(actionOf(press('±', { ...mod, altKey: true, shiftKey: true, code: 'Equal' }))).toBe('textLarger');
    expect(actionOf(press('–', { ...mod, altKey: true, code: 'Minus' }))).toBe('textSmaller');
    expect(actionOf(press('º', { ...mod, altKey: true, code: 'Digit0' }))).toBe('textReset');
  });

  it('tells a zoom key from a code size key by Option, whatever the layout types with it', () => {
    expect(actionOf(press('=', mod))).toBe('zoomIn');
    expect(actionOf(press('=', { ...mod, altKey: true }))).toBe('textLarger');
    expect(actionOf(press('-', mod))).toBe('zoomOut');
    expect(actionOf(press('-', { ...mod, altKey: true, code: 'Minus' }))).toBe('textSmaller');
  });

  it('wants the command key for all of them', () => {
    expect(actionOf(press('=', {}))).toBeNull();
    expect(actionOf(press('-', {}))).toBeNull();
    expect(actionOf(press('=', { altKey: true, code: 'Equal' }))).toBeNull();
  });
});

describe('acting on picked lines', () => {
  it('keeps Shift+C for a suggestion and plain c for a comment', () => {
    expect(actionOf(press('C', { shiftKey: true }))).toBe('suggestChange');
    expect(actionOf(press('c'))).toBe('comment');
  });

  it('leaves the command key’s versions of these letters to the app, but for ⌘E, which is Edit mode', () => {
    for (const key of ['t', 'y', 'z']) expect(actionOf(press(key, mod))).toBeNull();
    expect(actionOf(press('e', mod))).toBe('toggleEdit');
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

  it('shows Option as Alt off a Mac, before the command key as a Mac writes it', () => {
    expect(keycaps('⌥⌘=', true)).toEqual(['⌥', '⌘', '=']);
    expect(keycaps('⌥⌘=', false)).toEqual(['Alt', 'Ctrl', '=']);
    expect(keycaps('⌘⇧0', true)).toEqual(['⌘', '⇧', '0']);
  });

  it('shows a chord as its two presses and a plain key as itself', () => {
    expect(keycaps('g g', true)).toEqual(['g', 'g']);
    expect(keycaps('→', false)).toEqual(['→']);
    expect(keycaps('⇧J', false)).toEqual(['Shift', 'J']);
  });
});
