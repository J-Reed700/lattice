import { isMacOS } from '@/config/shortcuts';

/**
 * Review's keys (design §12.8), defined once: the page's key listener, the
 * column strip and the shortcuts modal all read this table, so a key that is
 * shown is a key that does something.
 *
 * Each entry's `keys` are written as the modal shows them, and the matcher
 * reads the same strings: `l`, `→`, `⇧J`, `G`, `⌘\`, `⌥⌘=`, `g g` (a chord: its
 * steps are separated by a space). `⌘` is Command on a Mac and Control
 * elsewhere, `⌥` is Option or Alt. A capital letter means Shift.
 *
 * What is pressed is read by what it types, not by what it takes to type it:
 * a symbol (`/`, `[`, `\`) matches whatever Shift, Option or AltGr it needs
 * on the person's layout, and a letter on a layout without Latin letters
 * matches by the key's place on the keyboard.
 */

export type ReviewAction =
  | 'nextColumn' | 'prevColumn' | 'nextChange' | 'prevChange'
  | 'nextDiscussion' | 'prevDiscussion' | 'pageDown' | 'pageUp'
  | 'comment' | 'toggleViewed' | 'toggleCollapse' | 'acceptDraft' | 'dismissDraft'
  | 'narrower' | 'wider' | 'toggleDiffMode' | 'toggleWrap'
  | 'firstColumn' | 'lastColumn' | 'filterPath' | 'refresh'
  | 'cycleToolbar' | 'toggleChat' | 'swapChatSide' | 'askChat'
  | 'overview' | 'submitReview'
  | 'zoomIn' | 'zoomOut' | 'zoomReset' | 'toggleMap' | 'textLarger' | 'textSmaller' | 'textReset'
  | 'suggestChange' | 'askTangent' | 'copyLink' | 'exploreLines'
  | 'toggleEdit' | 'saveFile';

export type ReviewActionHandlers = Partial<Record<ReviewAction, () => void>>;

/** Who runs the action: the column strip, or the page around it. */
export type KeyScope = 'strip' | 'page';

/** The delivery step an action arrives in; the table lists them all, only some are bound yet. */
export type KeySince = 'v1' | 'discussions' | 'chat' | 'forge' | 'handling' | 'edit';

export interface ReviewKey {
  action: ReviewAction;
  /** Each way to press it, as the shortcuts modal shows it. */
  keys: string[];
  label: string;
  scope: KeyScope;
  since: KeySince;
}

export const REVIEW_KEYMAP: readonly ReviewKey[] = [
  { action: 'nextColumn', keys: ['l', '→'], label: 'Next column', scope: 'strip', since: 'v1' },
  { action: 'prevColumn', keys: ['h', '←'], label: 'Previous column', scope: 'strip', since: 'v1' },
  { action: 'nextChange', keys: ['j'], label: 'Next change in the column', scope: 'strip', since: 'v1' },
  { action: 'prevChange', keys: ['k'], label: 'Previous change in the column', scope: 'strip', since: 'v1' },
  { action: 'nextDiscussion', keys: ['n'], label: 'Next discussion', scope: 'strip', since: 'discussions' },
  { action: 'prevDiscussion', keys: ['p'], label: 'Previous discussion', scope: 'strip', since: 'discussions' },
  { action: 'pageDown', keys: ['⇧J'], label: 'Scroll the column down a page', scope: 'strip', since: 'v1' },
  { action: 'pageUp', keys: ['⇧K'], label: 'Scroll the column up a page', scope: 'strip', since: 'v1' },
  { action: 'comment', keys: ['c'], label: 'Comment on the selection', scope: 'strip', since: 'discussions' },
  { action: 'toggleViewed', keys: ['v'], label: 'Toggle viewed, then go to the next unviewed column', scope: 'strip', since: 'v1' },
  { action: 'toggleCollapse', keys: ['x'], label: 'Collapse or expand the column', scope: 'strip', since: 'v1' },
  { action: 'acceptDraft', keys: ['a'], label: 'Accept the focused draft', scope: 'strip', since: 'chat' },
  { action: 'dismissDraft', keys: ['d'], label: 'Dismiss the focused draft', scope: 'strip', since: 'chat' },
  { action: 'narrower', keys: ['['], label: 'Narrower column', scope: 'strip', since: 'v1' },
  { action: 'wider', keys: [']'], label: 'Wider column', scope: 'strip', since: 'v1' },
  { action: 'toggleDiffMode', keys: ['s'], label: 'Unified or split', scope: 'page', since: 'v1' },
  { action: 'toggleWrap', keys: ['w'], label: 'Wrap lines', scope: 'page', since: 'v1' },
  { action: 'firstColumn', keys: ['g g'], label: 'First column', scope: 'strip', since: 'v1' },
  { action: 'lastColumn', keys: ['G'], label: 'Last column', scope: 'strip', since: 'v1' },
  { action: 'filterPath', keys: ['/'], label: 'Filter by path text', scope: 'page', since: 'v1' },
  { action: 'refresh', keys: ['r'], label: 'Refresh the review', scope: 'page', since: 'v1' },
  { action: 'cycleToolbar', keys: ['⌘\\'], label: 'Toolbar: full, compact, hidden', scope: 'page', since: 'v1' },
  { action: 'toggleChat', keys: ['⌘J'], label: 'Show or hide the chat', scope: 'page', since: 'chat' },
  { action: 'swapChatSide', keys: ['⌘⇧L'], label: 'Chat on the left or the right', scope: 'page', since: 'chat' },
  { action: 'askChat', keys: ['⌘↵'], label: 'Ask the chat about the selection', scope: 'strip', since: 'chat' },
  { action: 'overview', keys: ['o'], label: 'Overview column and back', scope: 'page', since: 'forge' },
  { action: 'submitReview', keys: ['⌘⇧↵'], label: 'Submit the review', scope: 'page', since: 'forge' },
  // Handling the change: how close the reader is, how large the code is, and what the picked lines can do.
  { action: 'zoomIn', keys: ['⌘=', '⌘+'], label: 'Zoom in: map, strip, focus', scope: 'page', since: 'handling' },
  { action: 'zoomOut', keys: ['⌘-'], label: 'Zoom out: focus, strip, map', scope: 'page', since: 'handling' },
  // ⌘0 is the app's Home, so the way back to the strip is ⌘⇧0.
  { action: 'zoomReset', keys: ['⌘⇧0'], label: 'Back to the strip', scope: 'page', since: 'handling' },
  { action: 'toggleMap', keys: ['z'], label: 'The map of every file, and back', scope: 'page', since: 'handling' },
  { action: 'textLarger', keys: ['⌥⌘=', '⌥⌘+'], label: 'Larger code', scope: 'page', since: 'handling' },
  { action: 'textSmaller', keys: ['⌥⌘-'], label: 'Smaller code', scope: 'page', since: 'handling' },
  { action: 'textReset', keys: ['⌥⌘0'], label: 'Code at its usual size', scope: 'page', since: 'handling' },
  { action: 'suggestChange', keys: ['⇧C'], label: 'Suggest a change on the selection', scope: 'strip', since: 'handling' },
  { action: 'askTangent', keys: ['t'], label: 'Ask a tangent about the selection', scope: 'strip', since: 'handling' },
  { action: 'copyLink', keys: ['y'], label: 'Copy a link to the selection', scope: 'strip', since: 'handling' },
  { action: 'exploreLines', keys: ['e'], label: 'Open the selection in Explorer', scope: 'strip', since: 'handling' },
  // Edit mode: typing in the new version of the files on disk.
  { action: 'toggleEdit', keys: ['⌘E'], label: 'Edit the files, or go back to reviewing', scope: 'page', since: 'edit' },
  { action: 'saveFile', keys: ['⌘S'], label: 'Save the file in the column', scope: 'strip', since: 'edit' },
];

/** What is bound so far. Later steps list their keys in the table and switch on here. */
const BOUND_SINCE: ReadonlySet<KeySince> = new Set<KeySince>(['v1', 'discussions', 'chat', 'forge', 'handling', 'edit']);

export const isBound = (entry: ReviewKey): boolean => BOUND_SINCE.has(entry.since);

/** The keys the shortcuts modal lists: the ones that do something today. */
export const boundReviewKeys = (): ReviewKey[] => REVIEW_KEYMAP.filter(isBound);

/** How an action's first key reads in a tooltip (`w`, `⌘\\`); nothing for an action that has no key yet. */
export const shortcutFor = (action: ReviewAction): string | undefined =>
  REVIEW_KEYMAP.find((entry) => entry.action === action && isBound(entry))?.keys[0];

const ARROWS: Record<string, string> = { '→': 'ArrowRight', '←': 'ArrowLeft', '↵': 'Enter' };

/**
 * Where the symbols that zoom sit on the keyboard. With Option or Shift held they type something else (`≠`, `)`),
 * so a binding that names either is read by the key's place.
 */
const KEY_PLACE: Record<string, string> = { '=': 'Equal', '+': 'Equal', '-': 'Minus', 0: 'Digit0' };
const MODIFIER_KEYS = new Set(['Shift', 'Control', 'Alt', 'Meta']);

/** Holding these down repeats them, which is what scrolling wants; every other action runs once per press. */
export const REPEATING_ACTIONS: ReadonlySet<ReviewAction> = new Set<ReviewAction>([
  'nextColumn',
  'prevColumn',
  'nextChange',
  'prevChange',
  'pageDown',
  'pageUp',
]);

const isLetter = (key: string) => /^[a-z]$/i.test(key);

/** Splits `⌘⇧L` into its modifiers and the key they hold down. */
function peelModifiers(text: string): { mod: boolean; shift: boolean; alt: boolean; rest: string } {
  let rest = text;
  let mod = false;
  let shift = false;
  let alt = false;
  while (rest.length > 1 && (rest.startsWith('⌘') || rest.startsWith('⇧') || rest.startsWith('⌥'))) {
    if (rest.startsWith('⌘')) mod = true;
    else if (rest.startsWith('⇧')) shift = true;
    else alt = true;
    rest = rest.slice(1);
  }
  return { mod, shift, alt, rest };
}

/**
 * One press. `key` is `event.key` for a named key or a symbol, and the lower
 * case letter for a letter. A symbol is typed with whatever the layout asks
 * for; a letter and a named key are typed with the Shift the binding names.
 */
interface Step {
  kind: 'letter' | 'symbol' | 'named';
  key: string;
  mod: boolean;
  shift: boolean;
  /** Option (Alt), which only a step with `⌘` names: the Option of a plain key is a layout's way of typing a symbol. */
  alt: boolean;
}

function parseStep(text: string): Step {
  const { mod, shift, alt, rest } = peelModifiers(text);
  const named = ARROWS[rest];
  if (named) return { kind: 'named', key: named, mod, shift, alt };
  // A capital letter on its own is the letter with Shift (`G`); after ⌘ it is how the key is written (`⌘J`), and Shift is `⇧`.
  if (isLetter(rest)) {
    return { kind: 'letter', key: rest.toLowerCase(), mod, shift: shift || (!mod && rest !== rest.toLowerCase()), alt };
  }
  return { kind: 'symbol', key: rest, mod, shift, alt };
}

/** The Latin letter a press types, or the one at its place on the keyboard where the layout has none. */
function letterOf(event: KeyboardEvent): string | null {
  if (isLetter(event.key)) return event.key.toLowerCase();
  // Cyrillic, Greek, Hebrew and the like: the key's name says which Latin letter sits there. `Dead`, IME and symbol keys are no letters.
  const place = /^\p{L}$/u.test(event.key) ? /^Key([A-Z])$/.exec(event.code) : null;
  return place ? place[1].toLowerCase() : null;
}

function stepMatches(step: Step, event: KeyboardEvent): boolean {
  // Windows and Linux report AltGr as Control with Alt; it types symbols, and is not a command.
  const altGraph = step.kind === 'symbol' && !step.mod && event.ctrlKey && event.altKey && !event.metaKey;
  if (step.mod) {
    const command = isMacOS() ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    if (!command || event.altKey !== step.alt) return false;
  } else if (!altGraph && (event.metaKey || event.ctrlKey)) {
    return false;
  }
  // A symbol may need Option on one layout and nothing on another; a letter or an arrow with Alt is the browser's.
  if (step.kind !== 'symbol' && event.altKey !== step.alt) return false;
  if (step.kind !== 'symbol' && event.shiftKey !== step.shift) return false;
  // A symbol ignores Shift, which a layout may need to type it, unless the binding names it: `⌘⇧0` is not `⌘0`, the app's Home.
  if (step.kind === 'symbol' && step.shift && !event.shiftKey) return false;
  if (step.kind === 'letter') return letterOf(event) === step.key;
  if (event.key === step.key) return true;
  const place = KEY_PLACE[step.key];
  return step.kind === 'symbol' && place !== undefined && (step.alt || step.shift) && event.code === place;
}

/** Each way to press an action: its presses as steps, and as the keys show them. */
const BOUND = REVIEW_KEYMAP.filter(isBound).flatMap((entry) =>
  entry.keys.map((keys) => ({ action: entry.action, steps: keys.split(' ').map(parseStep), ids: keys.split(' ') })),
);

export interface KeyMatch {
  action: ReviewAction | null;
  /** The first step of a chord that is half pressed; the caller forgets it after 800 ms. */
  pending: string | null;
}

/**
 * Reads one key press. `pending` is what the last press left half done (`g`
 * of `g g`); the caller keeps it between presses and lets it lapse after
 * 800 ms. A press that completes nothing starts afresh, so `g` then `j` is
 * the change key, not a lost chord. Modifier keys on their own change nothing.
 */
export function matchReviewKey(event: KeyboardEvent, pending: string | null): KeyMatch {
  if (MODIFIER_KEYS.has(event.key)) return { action: null, pending };
  if (pending !== null) {
    const completed = BOUND.find(
      ({ steps, ids }) => steps.length === 2 && ids[0] === pending && stepMatches(steps[1], event),
    );
    if (completed) return { action: completed.action, pending: null };
  }
  const single = BOUND.find(({ steps }) => steps.length === 1 && stepMatches(steps[0], event));
  if (single) return { action: single.action, pending: null };
  const started = BOUND.find(({ steps }) => steps.length === 2 && stepMatches(steps[0], event));
  return { action: null, pending: started ? started.ids[0] : null };
}

/** How long a half-pressed chord waits for its second key. */
export const CHORD_WINDOW_MS = 800;

/** The keycaps for one way to press an action: `⌘⇧L` is `Ctrl`, `Shift`, `L` off a Mac. */
export function keycaps(keys: string, isMac: boolean): string[] {
  return keys.split(' ').flatMap((text) => {
    const { mod, shift, alt, rest } = peelModifiers(text);
    return [
      ...(alt ? [isMac ? '⌥' : 'Alt'] : []),
      ...(mod ? [isMac ? '⌘' : 'Ctrl'] : []),
      ...(shift ? [isMac ? '⇧' : 'Shift'] : []),
      rest,
    ];
  });
}
