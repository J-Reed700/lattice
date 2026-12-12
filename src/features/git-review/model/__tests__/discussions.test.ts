import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import {
  anchorFixture,
  commentFixture,
  discussionFixture,
  draftFixture,
} from '../../__tests__/discussionFixtures';
import {
  anchorLabel,
  authorLabel,
  canApplySuggestion,
  canChangeComment,
  discussionOrder,
  draftIdsOf,
  excerpt,
  groupByColumn,
  groupByPath,
  holdsSide,
  isFileGone,
  isOpen,
  isOutdated,
  kindLabel,
  neighbour,
  noteOf,
  splitOutdated,
  suggestionEdit,
  visibleDiscussions,
} from '../discussions';

const at = (id: string, path: string, startLine: number, over: Partial<Wire.DiscussionDto> = {}) =>
  discussionFixture({ id, anchor: anchorFixture({ path, startLine, lineCount: 1 }), ...over });

describe('words', () => {
  it('names the kinds and the authors', () => {
    expect(kindLabel('must_fix')).toBe('Must fix');
    expect(kindLabel('praise')).toBe('Praise');
    expect(authorLabel('user')).toBe('You');
    expect(authorLabel('assistant')).toBe('Assistant');
    expect(authorLabel('forge')).toBe('Code host');
  });

  it('says where a discussion is, and cuts a comment to a line for a summary', () => {
    expect(anchorLabel(anchorFixture({ startLine: 11, lineCount: 2 }))).toBe('lines 11–12 (head)');
    expect(anchorLabel(anchorFixture({ side: 'base', startLine: 4, lineCount: 1 }))).toBe('line 4 (base)');
    expect(excerpt('  First line\nsecond line')).toBe('First line');
    expect(excerpt('x'.repeat(200), 10)).toBe('xxxxxxxxx…');
    expect(excerpt('')).toBe('');
  });

  it('lets the reader change their comments and the assistant’s, and not the code host’s', () => {
    expect(canChangeComment(commentFixture())).toBe(true);
    expect(canChangeComment(draftFixture())).toBe(true);
    expect(canChangeComment({ author: 'forge' } as never)).toBe(false);
  });
});

describe('suggestionEdit', () => {
  it('keeps a suggestion that was not touched, and has nothing to say when there was none and is none', () => {
    expect(suggestionEdit('let a = 1;', 'let a = 1;')).toEqual({ action: 'keep' });
    expect(suggestionEdit('', '')).toEqual({ action: 'keep' });
    expect(suggestionEdit(null, null)).toEqual({ action: 'keep' });
  });

  it('removes the suggestion the reader took away', () => {
    expect(suggestionEdit('let a = 1;', null)).toEqual({ action: 'remove' });
    expect(suggestionEdit('', null)).toEqual({ action: 'remove' });
  });

  it('replaces it with the new text, or adds one to a comment that had none', () => {
    expect(suggestionEdit('let a = 1;', 'let a = 2;')).toEqual({ action: 'replace', text: 'let a = 2;' });
    expect(suggestionEdit(null, 'let a = 2;')).toEqual({ action: 'replace', text: 'let a = 2;' });
  });

  it('takes an empty suggestion for a request to delete the lines, which is not a removal', () => {
    expect(suggestionEdit('let a = 1;', '')).toEqual({ action: 'replace', text: '' });
    expect(suggestionEdit(null, '')).toEqual({ action: 'replace', text: '' });
  });
});

describe('isFileGone', () => {
  it('is a discussion whose file is not in the round', () => {
    expect(isFileGone(discussionFixture({ anchorStatus: 'file_gone' }))).toBe(true);
    expect(isFileGone(discussionFixture({ anchorStatus: 'outdated' }))).toBe(false);
    expect(isFileGone(discussionFixture())).toBe(false);
  });
});

describe('drafts', () => {
  it('are the comments waiting in a discussion, wherever it is', () => {
    const list = [
      discussionFixture({ id: 'd1', comments: [commentFixture({ id: 'c1' }), draftFixture({ id: 'c2' })] }),
      discussionFixture({ id: 'd2', comments: [commentFixture({ id: 'c3' })] }),
      discussionFixture({ id: 'd3', comments: [draftFixture({ id: 'c4' }), draftFixture({ id: 'c5' })] }),
    ];
    expect(draftIdsOf(list)).toEqual(['c2', 'c4', 'c5']);
  });
});

describe('what shows', () => {
  const open = discussionFixture({ id: 'open' });
  const resolved = discussionFixture({ id: 'resolved', state: 'resolved' });
  const resolvedWithDraft = discussionFixture({
    id: 'resolved-draft',
    state: 'resolved',
    comments: [commentFixture(), draftFixture()],
  });

  it('is every discussion, or without the resolved ones that have nothing waiting for the reader', () => {
    const all = [open, resolved, resolvedWithDraft];
    expect(visibleDiscussions(all, false).map((d) => d.id)).toEqual(['open', 'resolved', 'resolved-draft']);
    expect(visibleDiscussions(all, true).map((d) => d.id)).toEqual(['open', 'resolved-draft']);
  });

  it('folds a resolved discussion until the reader unfolds it, and an open one until they fold it', () => {
    expect(isOpen({}, open)).toBe(true);
    expect(isOpen({}, resolved)).toBe(false);
    expect(isOpen({ resolved: true }, resolved)).toBe(true);
    expect(isOpen({ open: false }, open)).toBe(false);
  });

  it('splits the outdated discussions from the ones still on their lines', () => {
    const outdated = discussionFixture({ id: 'old', anchorStatus: 'outdated' });
    expect(isOutdated(outdated)).toBe(true);
    expect(isOutdated(discussionFixture({ anchorStatus: 'moved' }))).toBe(false);
    const { anchored, outdated: old } = splitOutdated([open, outdated]);
    expect(anchored.map((d) => d.id)).toEqual(['open']);
    expect(old.map((d) => d.id)).toEqual(['old']);
  });

  it('marks the lines as a draft, resolved or open discussion, and says so for a screen reader', () => {
    expect(noteOf(open, false)).toMatchObject({ tone: 'open', count: 1, folded: false });
    expect(noteOf(resolved, true)).toMatchObject({ tone: 'resolved', folded: true });
    expect(noteOf(resolvedWithDraft, false).tone).toBe('draft');
    expect(noteOf(open, true).label).toBe('Discussion, 1 comment, open. Press to show it.');
    expect(noteOf(open, false).label).toBe('Discussion, 1 comment, open. Press to fold it.');
  });

  it('gives the marker the first words of the thread to show on hover, by who wrote them', () => {
    expect(noteOf(open, false).preview).toBe('You: Why not a `Vec` here?');
    const long = discussionFixture({ comments: [commentFixture({ author: 'assistant', body: `${'word '.repeat(60)}\nsecond line` })] });
    const preview = noteOf(long, false).preview ?? '';
    expect(preview.startsWith('Assistant: word word')).toBe(true);
    expect(preview.endsWith('…')).toBe(true);
    expect(preview).not.toContain('second line');
  });
});

describe('groupByPath', () => {
  it('groups by file, each file’s discussions by their lines and then by when they began', () => {
    const grouped = groupByPath([
      at('late', 'a.rs', 20),
      at('b', 'b.rs', 1),
      at('early', 'a.rs', 3),
      at('same-line-later', 'a.rs', 3, { createdAt: 1_700_000_000_500 }),
    ]);
    expect([...grouped.keys()]).toEqual(['a.rs', 'b.rs']);
    expect(grouped.get('a.rs')?.map((d) => d.id)).toEqual(['early', 'same-line-later', 'late']);
  });
});

describe('holdsSide', () => {
  it('is the sides of a file that have lines of its own: not the base of an added file or a copy, nor the head of a deleted one', () => {
    expect(holdsSide('modified', 'base')).toBe(true);
    expect(holdsSide('modified', 'head')).toBe(true);
    expect(holdsSide('renamed', 'base')).toBe(true);
    expect(holdsSide('added', 'head')).toBe(true);
    expect(holdsSide('added', 'base')).toBe(false);
    expect(holdsSide('deleted', 'base')).toBe(true);
    expect(holdsSide('deleted', 'head')).toBe(false);
    expect(holdsSide('copied', 'head')).toBe(true);
    expect(holdsSide('copied', 'base')).toBe(false);
  });
});

describe('groupByColumn', () => {
  const column = (path: string, over: Partial<Wire.FileChangeDto> = {}) => ({ path, oldPath: null, status: 'modified' as const, ...over });
  const onSide = (id: string, path: string, side: 'base' | 'head', startLine: number) =>
    discussionFixture({ id, anchor: anchorFixture({ path, side, startLine, lineCount: 1 }) });

  it('holds a renamed file’s base lines under the name it had and its head lines under the name it has', () => {
    const renamed = column('new.rs', { oldPath: 'old.rs', status: 'renamed' });
    const grouped = groupByColumn(
      [column('a.rs'), renamed],
      [onSide('head', 'new.rs', 'head', 9), onSide('base', 'old.rs', 'base', 2), onSide('plain', 'a.rs', 'base', 1)],
    );
    expect(grouped.get('new.rs')?.map((d) => d.id)).toEqual(['base', 'head']);
    expect(grouped.get('a.rs')?.map((d) => d.id)).toEqual(['plain']);
    expect(grouped.has('old.rs')).toBe(false);
  });

  it('does not give a base discussion to a file the round added: it has no base lines', () => {
    const grouped = groupByColumn(
      [column('a.rs', { status: 'added' })],
      [onSide('was-base', 'a.rs', 'base', 3), onSide('on-head', 'a.rs', 'head', 3)],
    );
    expect(grouped.get('a.rs')?.map((d) => d.id)).toEqual(['on-head']);
  });

  it('does not give a head discussion to a file the round deleted: it has no head lines', () => {
    const grouped = groupByColumn(
      [column('a.rs', { status: 'deleted' })],
      [onSide('on-head', 'a.rs', 'head', 3), onSide('on-base', 'a.rs', 'base', 3)],
    );
    expect(grouped.get('a.rs')?.map((d) => d.id)).toEqual(['on-base']);
  });

  it('keeps a copy’s source’s base discussions in the source’s column, not in both', () => {
    const grouped = groupByColumn(
      [column('src.rs'), column('copy.rs', { oldPath: 'src.rs', status: 'copied' })],
      [onSide('source-base', 'src.rs', 'base', 4), onSide('copy-head', 'copy.rs', 'head', 1)],
    );
    expect(grouped.get('src.rs')?.map((d) => d.id)).toEqual(['source-base']);
    expect(grouped.get('copy.rs')?.map((d) => d.id)).toEqual(['copy-head']);
  });

  it('shows no discussion whose file is not in the round: those are listed apart', () => {
    const gone = (id: string, path: string) =>
      discussionFixture({ id, anchorStatus: 'file_gone', anchor: anchorFixture({ path, side: 'head', startLine: 2, lineCount: 1 }) });
    const grouped = groupByColumn([column('a.rs', { status: 'deleted' }), column('b.rs')], [gone('on-deleted', 'a.rs'), gone('on-kept', 'b.rs')]);
    expect(grouped.size).toBe(0);
  });

  it('has no entry for a column without discussions', () => {
    expect(groupByColumn([column('a.rs')], []).size).toBe(0);
  });
});

describe('walking the discussions', () => {
  const paths = ['a.rs', 'b.rs', 'c.rs'];
  const byPath = groupByPath([
    at('a-late', 'a.rs', 30),
    at('a-early', 'a.rs', 2),
    at('a-old', 'a.rs', 9, { anchorStatus: 'outdated' }),
    at('c-1', 'c.rs', 5),
    at('c-done', 'c.rs', 8, { state: 'resolved' }),
  ]);

  it('goes column by column in the strip’s order, each column’s outdated first, then by lines', () => {
    expect(discussionOrder(paths, byPath, false).map((stop) => stop.id)).toEqual(['a-old', 'a-early', 'a-late', 'c-1', 'c-done']);
    expect(discussionOrder(paths, byPath, false)[0]).toEqual({ id: 'a-old', path: 'a.rs', outdated: true });
    expect(discussionOrder(['c.rs', 'a.rs'], byPath, false).map((stop) => stop.id).slice(0, 2)).toEqual(['c-1', 'c-done']);
  });

  it('skips what Hide resolved hides', () => {
    expect(discussionOrder(paths, byPath, true).map((stop) => stop.id)).toEqual(['a-old', 'a-early', 'a-late', 'c-1']);
  });

  const order = discussionOrder(paths, byPath, false);

  it('steps from the focused discussion, round the ends', () => {
    expect(neighbour(order, 'a-early', 1, null, paths)?.id).toBe('a-late');
    expect(neighbour(order, 'a-early', -1, null, paths)?.id).toBe('a-old');
    expect(neighbour(order, 'c-done', 1, null, paths)?.id).toBe('a-old');
    expect(neighbour(order, 'a-old', -1, null, paths)?.id).toBe('c-done');
  });

  it('starts from the current column when no discussion is focused', () => {
    expect(neighbour(order, null, 1, 'b.rs', paths)?.id).toBe('c-1');
    expect(neighbour(order, null, -1, 'b.rs', paths)?.id).toBe('a-late');
    expect(neighbour(order, null, 1, 'a.rs', paths)?.id).toBe('a-old');
    // A focus that is no longer in the walk is none.
    expect(neighbour(order, 'gone', 1, 'c.rs', paths)?.id).toBe('c-1');
  });

  it('starts at the ends when there is no column either, and has nowhere to go without discussions', () => {
    expect(neighbour(order, null, 1, null, paths)?.id).toBe('a-old');
    expect(neighbour(order, null, -1, null, paths)?.id).toBe('c-done');
    expect(neighbour([], null, 1, 'a.rs', paths)).toBeNull();
  });
});

describe('which suggestions can be put in the file', () => {
  const suggesting = (over: Partial<Wire.CommentDto> = {}) => commentFixture({ suggestion: 'let a = 2;', ...over });

  it('takes the reader’s and the model’s, on lines of the new version that are where they were written', () => {
    expect(canApplySuggestion(discussionFixture(), suggesting())).toBe(true);
    expect(canApplySuggestion(discussionFixture(), suggesting({ author: 'assistant' }))).toBe(true);
    expect(canApplySuggestion(discussionFixture(), draftFixture({ suggestion: 'x' }))).toBe(true);
    expect(canApplySuggestion(discussionFixture({ anchorStatus: 'moved' }), suggesting())).toBe(true);
  });

  it('takes an empty suggestion, which asks for the lines to go', () => {
    expect(canApplySuggestion(discussionFixture(), suggesting({ suggestion: '' }))).toBe(true);
  });

  it('refuses a comment that suggests nothing', () => {
    expect(canApplySuggestion(discussionFixture(), commentFixture())).toBe(false);
  });

  it('refuses lines of the old version, which are not in the file', () => {
    expect(canApplySuggestion(discussionFixture({ anchor: anchorFixture({ side: 'base' }) }), suggesting())).toBe(false);
  });

  it('refuses lines that changed since, and a file that left the round', () => {
    expect(canApplySuggestion(discussionFixture({ anchorStatus: 'outdated' }), suggesting())).toBe(false);
    expect(canApplySuggestion(discussionFixture({ anchorStatus: 'file_gone' }), suggesting())).toBe(false);
  });

  it('refuses what is the code host’s: its threads and its comments', () => {
    expect(canApplySuggestion(discussionFixture({ origin: 'forge' }), suggesting())).toBe(false);
    expect(canApplySuggestion(discussionFixture(), suggesting({ author: 'forge' }))).toBe(false);
  });
});
