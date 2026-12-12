import { useCallback, useEffect, useMemo } from 'react';

import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { DiscussionWidget } from '../components/DiscussionWidget';
import { NewDiscussion, newDiscussionDraftKey } from '../components/NewDiscussion';
import { lastLineOf, quoteLines, sameSelection } from '../model/anchors';
import {
  holdsSide,
  isOpen,
  noteOf,
  NOT_THIS_FILES_LINES,
  splitOutdated,
  visibleDiscussions,
} from '../model/discussions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

import type { InlineBlock } from '../components/DiffView';

/** The block of the composer: one at a time, so one key. */
export const COMPOSER_BLOCK = 'composer';

export interface ColumnDiscussionsInput {
  path: string;
  /** The name the file had before a rename or copy, which its base lines are anchored under. */
  oldPath: string | null;
  /** The file's status, which says which of its sides can hold a discussion. */
  status: Wire.FileChangeDto['status'];
  reviewId: string;
  snapshotId: string;
  /** This file's discussions, in reading order. */
  discussions: readonly Wire.DiscussionDto[];
  /** The two versions' text, to quote the lines a comment starts on. */
  baseText: string | null;
  headText: string | null;
  /** Off while the column shows something other than the round's own diff, which the lines are not of. */
  enabled: boolean;
  /** The folder whose files a suggestion can be put in (see `DiscussionWidgetProps.applyRoot`), or `null`. */
  applyRoot?: string | null;
}

export interface ColumnDiscussions {
  /** What the diff view draws between its lines: the discussions on the file, and the composer. */
  blocks: InlineBlock[];
  /** The discussions whose lines changed in a later round, for the band at the top of the column. */
  outdated: Wire.DiscussionDto[];
  bandOpen: boolean;
  onToggleBand: () => void;
  /** A gutter marker was pressed. */
  onToggleBlock: (keys: readonly string[]) => void;
  /** The "+" beside a line was pressed: start a discussion on these lines. */
  onAdd: (target: LineSelection) => void;
  /** The block a key asked to scroll to, if this column has it. */
  reveal: string | null;
  onRevealed: (key: string) => void;
}

/**
 * What a column draws of its discussions (design §12.4): a block under the
 * last line of each, the composer where one is being written, and the
 * outdated ones apart. The state the reader changes (what is folded, what is
 * hidden, where the composer is open) is the discussion store's; what is
 * written is the backend's.
 */
export function useColumnDiscussions({
  path,
  oldPath,
  status,
  reviewId,
  snapshotId,
  discussions,
  baseText,
  headText,
  enabled,
  applyRoot = null,
}: ColumnDiscussionsInput): ColumnDiscussions {
  const hideResolved = useDiscussionViewStore((state) => state.hideResolved);
  const folds = useDiscussionViewStore((state) => state.folds);
  const bands = useDiscussionViewStore((state) => state.bands);
  const composer = useDiscussionViewStore((state) => state.composer);
  const composerSuggests = useDiscussionViewStore((state) => state.composerSuggests);
  const focusedDiscussion = useDiscussionViewStore((state) => state.focusedDiscussion);
  const revealKey = useDiscussionViewStore((state) => state.reveal);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setBand = useDiscussionViewStore((state) => state.setBand);
  const openComposer = useDiscussionViewStore((state) => state.openComposer);
  const closeComposer = useDiscussionViewStore((state) => state.closeComposer);
  const setFocusedDiscussion = useDiscussionViewStore((state) => state.setFocusedDiscussion);
  const clearReveal = useDiscussionViewStore((state) => state.clearReveal);
  const setSelection = useReviewViewStore((state) => state.setSelection);

  const { anchored, outdated } = useMemo(
    () => splitOutdated(visibleDiscussions(discussions, hideResolved)),
    [discussions, hideResolved],
  );

  const blocks = useMemo<InlineBlock[]>(() => {
    if (!enabled) return [];
    const list: InlineBlock[] = anchored.map((discussion) => {
      const open = isOpen(folds, discussion);
      return {
        key: discussion.id,
        side: discussion.anchor.side,
        startLine: discussion.anchor.startLine,
        endLine: lastLineOf(discussion.anchor),
        note: noteOf(discussion, !open),
        content: (
          <DiscussionWidget
            discussion={discussion}
            reviewId={reviewId}
            folded={!open}
            focused={focusedDiscussion === discussion.id}
            onToggleFold={() => setFold(discussion.id, !open)}
            onFocusDiscussion={() => setFocusedDiscussion(discussion.id)}
            applyRoot={applyRoot}
          />
        ),
      };
    });
    if (composer?.path === path) {
      list.push({
        key: COMPOSER_BLOCK,
        side: composer.side,
        startLine: composer.startLine,
        endLine: lastLineOf(composer),
        note: null,
        content: (
          <NewDiscussion
            // The composer is one block whatever lines it is on: each lines' own, so what was begun for the
            // last ones (the kind, a suggestion, a refusal) is not carried to these.
            key={newDiscussionDraftKey(reviewId, composer)}
            reviewId={reviewId}
            snapshotId={snapshotId}
            target={composer}
            oldPath={oldPath}
            suggest={composerSuggests}
            quoted={quoteLines(composer.side === 'base' ? baseText : headText, composer.startLine, composer.lineCount)}
            onPosted={(discussion) => {
              closeComposer();
              if (sameSelection(useReviewViewStore.getState().selection, composer)) setSelection(null);
              setFocusedDiscussion(discussion.id);
            }}
            onCancel={closeComposer}
          />
        ),
      });
    }
    return list;
  }, [
    anchored,
    applyRoot,
    baseText,
    closeComposer,
    composer,
    composerSuggests,
    enabled,
    focusedDiscussion,
    folds,
    headText,
    oldPath,
    path,
    reviewId,
    setFocusedDiscussion,
    setFold,
    setSelection,
    snapshotId,
  ]);

  const onToggleBlock = useCallback(
    (keys: readonly string[]) => {
      // Any of them open: fold them all; all of them folded: show them all. A key that is no discussion's is a
      // tangent's, which shows folded until it is opened.
      const shown = keys.some((key) => {
        const discussion = anchored.find((entry) => entry.id === key);
        return discussion === undefined ? folds[key] === true : isOpen(folds, discussion);
      });
      for (const key of keys) setFold(key, !shown);
    },
    [anchored, folds, setFold],
  );

  const onAdd = useCallback(
    (target: LineSelection) => {
      if (!holdsSide(status, target.side)) {
        toast.info(NOT_THIS_FILES_LINES.title, { message: NOT_THIS_FILES_LINES.message });
        return;
      }
      setSelection(target);
      openComposer(target);
    },
    [openComposer, setSelection, status],
  );

  // A key walked to an outdated discussion: open the band that holds it. The band's own widget takes the focus.
  useEffect(() => {
    if (revealKey === null || !outdated.some((discussion) => discussion.id === revealKey)) return;
    setBand(path, true);
    clearReveal(revealKey);
  }, [clearReveal, outdated, path, revealKey, setBand]);

  const reveal = revealKey !== null && blocks.some((block) => block.key === revealKey) ? revealKey : null;

  return {
    blocks,
    outdated,
    bandOpen: bands[path] === true,
    onToggleBand: () => setBand(path, bands[path] !== true),
    onToggleBlock,
    onAdd,
    reveal,
    onRevealed: clearReveal,
  };
}
