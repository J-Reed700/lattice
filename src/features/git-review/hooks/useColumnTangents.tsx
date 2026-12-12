import { useCallback, useMemo } from 'react';

import { useCodeTangents } from '@/features/code-tangents';
import type * as Wire from '@/lib/bindings';

import { TangentBlock } from '../components/TangentBlock';
import { fileTangents, lastTangentLine, tangentNote } from '../model/tangents';
import { useDiscussionViewStore } from '../stores/discussionViewStore';

import type { InlineBlock } from '../components/DiffView';

export interface ColumnTangentsInput {
  /** The repository's folder; without one there is nothing to read tangents of. */
  root: string | null;
  path: string;
  /** The file's name in the old version, when it was renamed: the tangents on that version's lines are under it. */
  oldPath: string | null;
  round: Pick<Wire.SnapshotDto, 'headKind' | 'headCommit' | 'baseCommit'>;
  /** The two versions' text, to tell whether the lines of a tangent on the files on disk are still the ones it was asked about. */
  baseText: string | null;
  headText: string | null;
  /** Off while the column shows something other than the round's own diff, which the lines are not of. */
  enabled: boolean;
}

/**
 * What a column draws of the file's tangents (design §12.12): a block under
 * each one's last line, folded to a line or open as the tangent's own
 * conversation, with a marker on its lines in the gutter. Whether one is open
 * is kept with the discussions' folds, by the tangent's id; a tangent shows
 * folded until the reader opens it, unless it was just asked.
 */
export function useColumnTangents({ root, path, oldPath, round, baseText, headText, enabled }: ColumnTangentsInput): InlineBlock[] {
  const { tangents } = useCodeTangents(root, path);
  const { tangents: underOldName } = useCodeTangents(root, oldPath);
  const folds = useDiscussionViewStore((state) => state.folds);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const focusedTangent = useDiscussionViewStore((state) => state.focusedTangent);
  const setFocusedTangent = useDiscussionViewStore((state) => state.setFocusedTangent);
  const clearFocus = useCallback(() => setFocusedTangent(null), [setFocusedTangent]);

  const { headKind, headCommit, baseCommit } = round;
  const placed = useMemo(
    () =>
      enabled
        ? fileTangents(
            { oldPath },
            { path: tangents, oldPath: underOldName },
            { headKind, headCommit, baseCommit },
            { base: baseText, head: headText },
          )
        : [],
    [baseCommit, baseText, enabled, headCommit, headKind, headText, oldPath, tangents, underOldName],
  );

  return useMemo(
    () =>
      placed.map(({ tangent, side }): InlineBlock => {
        const open = folds[tangent.id] === true;
        return {
          key: tangent.id,
          side,
          startLine: tangent.anchor.startLine,
          endLine: lastTangentLine(tangent),
          note: tangentNote(tangent, !open),
          content: (
            <TangentBlock
              tangent={tangent}
              side={side}
              open={open}
              focus={focusedTangent === tangent.id}
              onFocused={clearFocus}
              onToggle={() => setFold(tangent.id, !open)}
            />
          ),
        };
      }),
    [clearFocus, focusedTangent, folds, placed, setFold],
  );
}
