import { memo, useCallback, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type Ref } from 'react';

import { History } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

import { FileColumnBody, NO_CHOICES, type ColumnChoices, type InlineDiffProps } from './FileColumnBody';
import { explorerLink, FileColumnHeader, type ColumnFlag } from './FileColumnHeader';
import { OutdatedBand } from './OutdatedBand';
import { useInterdiff } from '../api/discussions';
import { useFileDiff } from '../api/queries';
import { useColumnDiscussions } from '../hooks/useColumnDiscussions';
import { useColumnEdit } from '../hooks/useColumnEdit';
import { useColumnFloating } from '../hooks/useColumnFloating';
import { useColumnTangents } from '../hooks/useColumnTangents';
import { clampWidth, isComparing, WIDTH_STEP_PX } from '../model/columns';
import { columnEditBlock } from '../model/editability';
import { statusLabel } from '../model/filter';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useEditViewStore } from '../stores/editViewStore';
import { MAX_COLUMN_PX, MIN_COLUMN_PX, type ColumnViewMode, type DiffMode, type LineSelection } from '../stores/reviewViewStore';

import type { DiffViewHandle, DiffViewMemory } from './DiffView';
import type { SelectionAction } from '../model/selectionActions';
import type { RoundRevisions } from '../model/tangents';

export { explorerLink, type ColumnChoices };

const NO_DISCUSSIONS: readonly Wire.DiscussionDto[] = [];
const NO_INLINE: InlineDiffProps = {};
const IGNORE = (): void => undefined;

export interface FileColumnProps {
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  /** The repository's folder, for opening it in Explorer and for the tangents asked about its files. */
  root: string | null;
  /** The round's two commits: the version of a file a tangent is about. */
  round: RoundRevisions;
  /** Focus reads the file whole, with its runs of unchanged lines open. */
  openUnchanged?: boolean;
  /** One of the actions on the picked lines was chosen from the bar that floats against them. */
  onAction?: (action: SelectionAction) => void;
  /** The column's own width, in pixels. */
  width: number;
  collapsed: boolean;
  focused: boolean;
  mode: DiffMode;
  viewMode?: ColumnViewMode;
  wrap: boolean;
  options: Wire.DiffOptionsDto;
  selection: LineSelection | null;
  memory?: DiffViewMemory | null;
  onMemory?: (memory: DiffViewMemory) => void;
  /** The strip is at rest, so this column may read its diff; while it moves, a column it passes does not. */
  load?: boolean;
  /** What the reader chose here before, if this column was mounted before. */
  choices?: ColumnChoices;
  onChoices?: (choices: ColumnChoices) => void;
  /** The discussions on this file, in reading order. */
  discussions?: readonly Wire.DiscussionDto[];
  /** The latest round's number, when the file can be compared with an earlier round of the review (more than one round, whatever the heads). */
  latestRound?: number;
  onSelect: (selection: LineSelection | null) => void;
  onToggleViewed: () => void;
  onToggleCollapse: () => void;
  /** The width while the edge is dragged, and once more with `commit` when it is let go. */
  onResize: (px: number, commit: boolean) => void;
  /** The reader worked in this column. */
  onFocus: () => void;
  diffRef?: Ref<DiffViewHandle>;
}

/**
 * One changed file as a column (design §12.2): a header that stays put, and
 * under it the diff, or a card where there is no text to diff. A collapsed
 * column is a 36 px tab with the file's name down it.
 *
 * In Edit mode (design §12.13) a column whose file can be edited gives the diff
 * something to type in, shows a dot (and a Save button) while the file has text
 * that is not saved, and says "Read only", with the reason, when it cannot be edited.
 */
function FileColumnView({
  file,
  reviewId,
  snapshotId,
  root,
  round,
  openUnchanged = false,
  onAction,
  width,
  collapsed,
  focused,
  mode,
  viewMode,
  wrap,
  options,
  selection,
  load = true,
  choices: remembered,
  onChoices,
  discussions = NO_DISCUSSIONS,
  latestRound,
  memory,
  onMemory,
  onSelect,
  onToggleViewed,
  onToggleCollapse,
  onResize,
  onFocus,
  diffRef,
}: FileColumnProps) {
  // "Load anyway" reads past the usual limit, once; "Show whole file" opens the folded runs. They are about
  // one round's text: a column that outlives a refresh starts the new round with what the strip kept for it.
  const [held, setHeld] = useState({ snapshotId, choices: remembered ?? NO_CHOICES });
  const choices = held.snapshotId === snapshotId ? held.choices : (remembered ?? NO_CHOICES);
  const { extended, wholeFile, since } = choices;
  const choose = useCallback(
    (choice: Partial<ColumnChoices>) => {
      const next = { ...choices, ...choice };
      setHeld({ snapshotId, choices: next });
      onChoices?.(next);
    },
    [choices, onChoices, snapshotId],
  );
  const drag = useRef<{ x: number; width: number; moved: boolean } | null>(null);
  const query = useFileDiff({
    reviewId,
    snapshotId,
    path: file.path,
    options,
    extended,
    enabled: load && !collapsed && file.status !== 'submodule',
  });
  // The rounds before the latest, which this file can be compared with (design §12.2).
  const earlierRounds = useMemo(
    () => Array.from({ length: Math.max(0, (latestRound ?? 1) - 1) }, (_unused, index) => index + 1),
    [latestRound],
  );
  const comparing = isComparing(since, latestRound);
  const interdiff = useInterdiff({
    reviewId,
    path: file.path,
    fromSequence: since ?? 0,
    latestSequence: latestRound ?? 0,
    options,
    extended,
    enabled: comparing && load && !collapsed,
  });
  // What the body shows: the round's own diff, or the file's change since another round.
  const view = comparing ? interdiff : query;
  const editing = useEditViewStore((state) => state.editing);
  // A suggestion is put in the file on disk, which is the review's head when it is of the working tree; not while a
  // file is being typed in, where what is on disk is not what the editor holds.
  const applyRoot = !editing && round.headKind === 'worktree' ? root : null;
  const baseText = query.data?.base?.text ?? null;
  const headText = query.data?.head?.text ?? null;
  const column = useColumnDiscussions({
    path: file.path,
    oldPath: file.oldPath,
    status: file.status,
    reviewId,
    snapshotId,
    discussions,
    baseText,
    headText,
    enabled: !comparing,
    applyRoot,
  });
  const columnEdit = useColumnEdit({
    root,
    path: file.path,
    editing,
    // A folded column is not read for editing; what was typed in it waits in the buffer.
    loaded: query.data !== undefined && !collapsed,
    blocked: comparing
      ? `This column shows the changes since round ${since}; go back to this round to edit it`
      : query.data
        ? columnEditBlock(file, query.data.base, query.data.head)
        : null,
    headText,
  });
  const tangents = useColumnTangents({ root, path: file.path, oldPath: file.oldPath, round, baseText, headText, enabled: !comparing });
  const blocks = useMemo(() => [...column.blocks, ...tangents], [column.blocks, tangents]);
  const revealKey = useDiscussionViewStore((state) => state.reveal);
  const floating = useColumnFloating({
    file,
    reviewId,
    root,
    round,
    comparing,
    selection,
    baseText,
    headText,
    onSelect,
    onAction,
  });

  const name = file.path.slice(file.path.lastIndexOf('/') + 1);
  const label = `${file.path}, ${statusLabel(file.status).toLowerCase()}`;

  if (collapsed) {
    return (
      <div
        role="group"
        aria-label={label}
        data-path={file.path}
        data-focused={focused || undefined}
        className="review-column review-column--collapsed"
        style={{ width }}
        onPointerDownCapture={onFocus}
        onFocusCapture={onFocus}
      >
        <button
          type="button"
          className="review-column__tab"
          aria-label={`Expand ${file.path}`}
          aria-expanded={false}
          title={file.path}
          onClick={onToggleCollapse}
        >
          <span className="review-column__tab-name">{name}</span>
          {columnEdit.dirty && (
            <span
              role="img"
              aria-label="Unsaved changes"
              title="Unsaved changes"
              className="pointer-events-none absolute left-1/2 top-0.5 h-2 w-2 -translate-x-1/2 rounded-full bg-accent"
            />
          )}
        </button>
      </div>
    );
  }

  const data = query.data;
  const counted = comparing ? interdiff.data : data;
  const added = counted?.diff.added ?? file.added;
  const removed = counted?.diff.removed ?? file.removed;
  const sides = [data?.base, data?.head];
  const flags: ColumnFlag[] = [];
  if (file.generated) flags.push({ text: 'Generated', title: `A generated file: ${file.generated}` });
  if (file.binary || sides.some((side) => side?.binary)) flags.push({ text: 'Binary', title: 'A binary file' });
  if (sides.some((side) => side?.lfs)) flags.push({ text: 'LFS', title: 'Stored with Git LFS; the text is its pointer file' });
  if (sides.some((side) => side?.lossy)) flags.push({ text: 'Lossy', title: 'Not valid UTF-8; shown with replacement characters' });
  if (columnEdit.reason !== null) flags.push({ text: 'Read only', title: columnEdit.reason });
  if (file.viewed === 'changedSince') flags.push({ text: 'Changed since viewed', title: 'You viewed this file before it changed' });
  if (file.oldMode && file.newMode && file.oldMode !== file.newMode) {
    flags.push({ text: `Mode ${file.newMode}`, title: `File mode ${file.oldMode} → ${file.newMode}` });
  }

  const oneSided = file.status === 'added' ? 'New file' : file.status === 'deleted' ? 'Deleted file' : null;
  const whole = wholeFile || openUnchanged;
  // Whether the unchanged lines are open is not part of it: that is changed in the editors in place, which keep their place.
  const effectiveViewMode = viewMode ?? mode;
  const memoryKey = [snapshotId, effectiveViewMode, options.whitespace, options.eol, extended, comparing ? since : ''].join('|');
  const tangentReveal = revealKey !== null && tangents.some((block) => block.key === revealKey) ? revealKey : null;
  const shown = view.data;
  const hasText = typeof shown?.base?.text === 'string' || typeof shown?.head?.text === 'string';

  const startDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { x: event.clientX, width, moved: false };
  };
  const moveDrag = (event: PointerEvent<HTMLDivElement>) => {
    const dragging = drag.current;
    if (!dragging) return;
    if (event.clientX !== dragging.x) dragging.moved = true;
    if (dragging.moved) onResize(clampWidth(dragging.width + event.clientX - dragging.x), false);
  };
  // A press on the edge that never moved is a click, and a click does not pin the width.
  const endDrag = (event: PointerEvent<HTMLDivElement>) => {
    const dragging = drag.current;
    drag.current = null;
    if (dragging?.moved) onResize(clampWidth(dragging.width + event.clientX - dragging.x), true);
  };
  const keyResize = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === 'ArrowRight' ? WIDTH_STEP_PX : event.key === 'ArrowLeft' ? -WIDTH_STEP_PX : 0;
    if (step === 0) return;
    event.preventDefault();
    onResize(clampWidth(width + step), true);
  };

  return (
    <div
      role="group"
      aria-label={label}
      data-path={file.path}
      data-focused={focused || undefined}
      className="review-column"
      style={{ width }}
      onPointerDownCapture={onFocus}
      onFocusCapture={onFocus}
    >
      <FileColumnHeader
        file={file}
        root={root}
        added={added}
        removed={removed}
        tangentCount={tangents.length}
        dirty={columnEdit.dirty}
        saving={columnEdit.saving}
        onSave={columnEdit.save}
        hasText={hasText}
        oneSided={oneSided}
        wholeFile={wholeFile}
        comparing={comparing}
        earlierRounds={earlierRounds}
        flags={flags}
        onToggleViewed={onToggleViewed}
        onToggleCollapse={onToggleCollapse}
        onChoose={choose}
      />
      <div className="review-column__body flex flex-col">
        {comparing ? (
          <div className="flex shrink-0 items-center gap-2 border-b border-border-subtle bg-accent-muted/40 px-3 py-1 text-xs text-text-primary">
            <History aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-accent" />
            <span className="min-w-0 truncate">Changes since round {since}</span>
            <button
              type="button"
              className="ml-auto shrink-0 rounded-sm underline-offset-4 hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => choose({ since: null })}
            >
              Back to this round
            </button>
          </div>
        ) : (
          <OutdatedBand
            reviewId={reviewId}
            discussions={column.outdated}
            open={column.bandOpen}
            onToggle={column.onToggleBand}
          />
        )}
        {columnEdit.moved && (
          <p role="status" className="shrink-0 border-b border-border-subtle bg-warning-muted/40 px-3 py-1 text-xs text-text-primary">
            This file changed on disk after the round was read. Refresh to read it again, so the comments follow its new lines.
          </p>
        )}
        <div className="relative min-h-0 flex-1">
          <FileColumnBody
            file={file}
            isPending={view.isPending}
            errorMessage={view.isError ? view.error.message : null}
            onRetry={() => void view.refetch()}
            data={view.data}
            mode={mode}
            viewMode={effectiveViewMode}
            wrap={wrap}
            // A pick is lines of the round, which a comparison's lines are not.
            selection={comparing ? null : selection}
            onSelect={comparing ? IGNORE : onSelect}
            memory={memory}
            onMemory={onMemory}
            diffRef={diffRef}
            choices={{ ...choices, wholeFile: whole, since: comparing ? choices.since : null }}
            memoryKey={memoryKey}
            onChoose={choose}
            inline={
              comparing
                ? NO_INLINE
                : {
                    blocks,
                    onToggleBlock: column.onToggleBlock,
                    onAdd: column.onAdd,
                    reveal: column.reveal ?? tangentReveal,
                    onRevealed: column.onRevealed,
                    floating,
                    edit: columnEdit.edit,
                  }
            }
          />
        </div>
      </div>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label={`Width of ${file.path}`}
        aria-valuenow={width}
        aria-valuemin={MIN_COLUMN_PX}
        aria-valuemax={MAX_COLUMN_PX}
        tabIndex={0}
        className="review-column__resize"
        onPointerDown={startDrag}
        onPointerMove={moveDrag}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onKeyDown={keyResize}
      />
    </div>
  );
}

export const FileColumn = memo(FileColumnView);
