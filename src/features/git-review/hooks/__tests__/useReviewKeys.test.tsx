import { fireEvent, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { isMacOS } from '@/config/shortcuts';

import { CHORD_WINDOW_MS, type ReviewAction, type ReviewActionHandlers } from '../../model/keymap';
import { useReviewKeys } from '../useReviewKeys';

const mod = isMacOS() ? { metaKey: true } : { ctrlKey: true };

function setup(options: { enabled?: boolean; handlers?: ReviewActionHandlers; takes?: boolean } = {}) {
  const handle = vi.fn((_action: ReviewAction) => options.takes ?? true);
  const stripRef = { current: { handle } };
  const handlers = options.handlers ?? {};
  const view = renderHook(
    (props: { enabled: boolean }) => useReviewKeys({ enabled: props.enabled, stripRef, handlers }),
    { initialProps: { enabled: options.enabled ?? true } },
  );
  return { handle, ...view };
}

/** Presses a key at `target`; false when something called preventDefault. */
const press = (key: string, init: KeyboardEventInit = {}, target: Element | Window = document.body) =>
  fireEvent.keyDown(target, { key, ...init });

const hosts: HTMLElement[] = [];

afterEach(() => {
  vi.useRealTimers();
  for (const host of hosts.splice(0)) host.remove();
});

describe('the page\'s key listener', () => {
  it('runs a page action itself and keeps it from the strip', () => {
    const toggleWrap = vi.fn();
    const { handle } = setup({ handlers: { toggleWrap } });
    expect(press('w')).toBe(false);
    expect(toggleWrap).toHaveBeenCalledOnce();
    expect(handle).not.toHaveBeenCalled();
  });

  it('hands every other action to the strip', () => {
    const { handle } = setup();
    press('l');
    press('J', { shiftKey: true });
    press('v');
    expect(handle.mock.calls.map(([action]) => action)).toEqual(['nextColumn', 'pageDown', 'toggleViewed']);
  });

  it('leaves the press to the browser when the strip does not take it', () => {
    const { handle } = setup({ takes: false });
    expect(press('j')).toBe(true);
    expect(handle).toHaveBeenCalledWith('nextChange');
  });

  it('runs the toolbar key with the command key held', () => {
    const cycleToolbar = vi.fn();
    setup({ handlers: { cycleToolbar } });
    press('\\', mod);
    expect(cycleToolbar).toHaveBeenCalledOnce();
  });

  it('ignores a key nothing binds', () => {
    const { handle } = setup();
    press('q');
    expect(handle).not.toHaveBeenCalled();
  });

  it('runs the code host’s keys on the page when it has them, and hands them to the strip when it has not', () => {
    const overview = vi.fn();
    const submitReview = vi.fn();
    const linked = setup({ handlers: { overview, submitReview } });
    press('o');
    press('Enter', { ...mod, shiftKey: true });
    expect(overview).toHaveBeenCalledOnce();
    expect(submitReview).toHaveBeenCalledOnce();
    expect(linked.handle).not.toHaveBeenCalled();
    linked.unmount();

    // A review of local changes registers neither, and the strip takes neither.
    const local = setup({ takes: false });
    press('o');
    press('Enter', { ...mod, shiftKey: true });
    expect(local.handle.mock.calls.map(([action]) => action)).toEqual(['overview', 'submitReview']);
  });

  it('hands the discussions’ keys to the strip', () => {
    const { handle } = setup();
    press('n');
    press('p');
    press('c');
    press('a');
    press('d');
    press('Enter', mod);
    expect(handle.mock.calls.map(([action]) => action)).toEqual([
      'nextDiscussion',
      'prevDiscussion',
      'comment',
      'acceptDraft',
      'dismissDraft',
      'askChat',
    ]);
  });

  it('runs the chat’s page keys itself, and leaves them to the page', () => {
    const toggleChat = vi.fn();
    const swapChatSide = vi.fn();
    const { handle } = setup({ handlers: { toggleChat, swapChatSide } });
    press('j', mod);
    press('L', { ...mod, shiftKey: true });
    expect(toggleChat).toHaveBeenCalledOnce();
    expect(swapChatSide).toHaveBeenCalledOnce();
    expect(handle).not.toHaveBeenCalled();
  });

  it('does not repeat a key that comments or settles drafts while it is held down', () => {
    const { handle } = setup();
    press('c', { repeat: true });
    press('a', { repeat: true });
    expect(handle).not.toHaveBeenCalled();
  });

  it('ignores a press with the command key held that is not its own', () => {
    const { handle } = setup();
    press('l', mod);
    press('r', mod);
    expect(handle).not.toHaveBeenCalled();
  });

  it('hands ⌘S to the strip, which saves the file in the column, and runs ⌘E itself', () => {
    const toggleEdit = vi.fn();
    const { handle } = setup({ handlers: { toggleEdit } });
    press('s', mod);
    press('e', mod);
    expect(handle.mock.calls.map(([action]) => action)).toEqual(['saveFile']);
    expect(toggleEdit).toHaveBeenCalledOnce();
  });

  it('ignores a press something nearer has already handled', () => {
    const { handle } = setup();
    document.body.addEventListener('keydown', (event) => event.preventDefault(), { once: true });
    press('j');
    expect(handle).not.toHaveBeenCalled();
  });
});

describe('where a key is somebody else\'s', () => {
  const inside = (markup: string) => {
    const host = document.createElement('div');
    host.innerHTML = markup;
    document.body.append(host);
    hosts.push(host);
    return host.firstElementChild as HTMLElement;
  };

  it.each([
    ['an input', '<input />'],
    ['a textarea', '<textarea></textarea>'],
    ['a select', '<select><option>a</option></select>'],
    ['an editable element', '<div contenteditable="true"></div>'],
    ['a combobox', '<button role="combobox">Branch</button>'],
    ['a menu', '<div role="menu"><button>Rename</button></div>'],
    ['a tab list', '<div role="tablist"><button role="tab">Unified</button></div>'],
    ['a dialog', '<div role="dialog"><button>Cancel</button></div>'],
  ])('leaves a press in %s alone', (_name, markup) => {
    const { handle } = setup();
    const container = inside(markup);
    press('j', {}, container.querySelector('button, option, input, textarea, select') ?? container);
    expect(handle).not.toHaveBeenCalled();
  });

  it('leaves the keys of a comment being written to the composer: they are typed, not run', () => {
    const { handle } = setup();
    const field = inside('<textarea aria-label="Comment"></textarea>');
    for (const key of ['n', 'p', 'c', 'a', 'd']) press(key, {}, field);
    press('Enter', mod, field);
    expect(handle).not.toHaveBeenCalled();
  });

  it('reads a command key pressed in a code editor being typed in, and leaves its plain keys to the text', () => {
    const toggleEdit = vi.fn();
    const { handle } = setup({ handlers: { toggleEdit } });
    const content = inside('<div class="cm-content" role="textbox" contenteditable="true"></div>');
    press('j', {}, content);
    press('e', {}, content);
    expect(handle).not.toHaveBeenCalled();
    press('e', mod, content);
    expect(toggleEdit).toHaveBeenCalledOnce();
    press('s', mod, content);
    expect(handle).toHaveBeenCalledWith('saveFile');
  });

  it('leaves a command key to a field drawn inside the code editor, such as a comment being written under a line', () => {
    const toggleEdit = vi.fn();
    const { handle } = setup({ handlers: { toggleEdit } });
    const content = inside(
      '<div class="cm-content" contenteditable="true"><div class="cm-inline-block" contenteditable="false"><textarea></textarea><button>Reply</button></div></div>',
    );
    const field = content.querySelector('textarea') as HTMLElement;
    press('e', mod, field);
    press('s', mod, field);
    press('Enter', { ...mod, shiftKey: true }, field);
    expect(toggleEdit).not.toHaveBeenCalled();
    expect(handle).not.toHaveBeenCalled();
    // A control of that block that takes no typing is the editor's own ground again.
    press('e', mod, content.querySelector('button') as HTMLElement);
    expect(toggleEdit).toHaveBeenCalledOnce();
  });

  it('leaves a command key to any other editable element, which is no code editor', () => {
    const toggleEdit = vi.fn();
    setup({ handlers: { toggleEdit } });
    press('e', mod, inside('<div contenteditable="true"></div>'));
    press('e', mod, inside('<textarea></textarea>'));
    expect(toggleEdit).not.toHaveBeenCalled();
  });

  it('still reads a press in a read-only code view, which is not editable', () => {
    const { handle } = setup();
    const content = inside('<div class="cm-content" role="textbox" contenteditable="false"></div>');
    press('j', {}, content);
    expect(handle).toHaveBeenCalledWith('nextChange');
  });
});

describe('the first column chord', () => {
  it('is g then g', () => {
    const { handle } = setup();
    press('g');
    expect(handle).not.toHaveBeenCalled();
    press('g');
    expect(handle).toHaveBeenCalledWith('firstColumn');
  });

  it('lapses after 800 ms', () => {
    vi.useFakeTimers();
    const { handle } = setup();
    press('g');
    vi.advanceTimersByTime(CHORD_WINDOW_MS);
    press('g');
    expect(handle).not.toHaveBeenCalled();
    // That second g began a chord of its own.
    press('g');
    expect(handle).toHaveBeenCalledWith('firstColumn');
  });

  it('holds while a modifier key goes down between the two presses', () => {
    const { handle } = setup();
    press('g');
    press('Shift', { shiftKey: true });
    press('g');
    expect(handle).toHaveBeenCalledWith('firstColumn');
  });

  it('is dropped by a press that is another key', () => {
    const { handle } = setup();
    press('g');
    press('j');
    press('g');
    expect(handle.mock.calls.map(([action]) => action)).toEqual(['nextChange']);
  });
});

describe('when there is no review', () => {
  it('listens to nothing', () => {
    const toggleWrap = vi.fn();
    const { handle } = setup({ enabled: false, handlers: { toggleWrap } });
    press('w');
    press('l');
    expect(toggleWrap).not.toHaveBeenCalled();
    expect(handle).not.toHaveBeenCalled();
  });

  it('starts and stops with the review', () => {
    const { handle, rerender, unmount } = setup({ enabled: false });
    rerender({ enabled: true });
    press('l');
    expect(handle).toHaveBeenCalledTimes(1);
    unmount();
    press('l');
    expect(handle).toHaveBeenCalledTimes(1);
  });
});
