import { memo, useCallback } from 'react';

import type * as Wire from '@/lib/bindings';

import { FileColumn, type ColumnChoices } from './FileColumn';
import { directoryOf } from '../model/columns';

import type { DiffViewHandle, DiffViewMemory } from './DiffView';
import type { SelectionAction } from '../model/selectionActions';
import type { RoundRevisions } from '../model/tangents';
import type { ColumnViewMode, DiffMode, LineSelection } from '../stores/reviewViewStore';

export interface ColumnStripSlotProps {
  index: number;
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  root: string | null;
  round: RoundRevisions;
  openUnchanged: boolean;
  left: number;
  slotWidth: number;
  columnWidth: number;
  divider: boolean;
  collapsed: boolean;
  focused: boolean;
  mode: DiffMode;
  viewMode?: ColumnViewMode;
  wrap: boolean;
  options: Wire.DiffOptionsDto;
  selection: LineSelection | null;
  load: boolean;
  choiceKey: string;
  memory: DiffViewMemory | null;
  choices: ColumnChoices | undefined;
  discussions: readonly Wire.DiscussionDto[] | undefined;
  latestRound: number | undefined;
  onAction: (action: SelectionAction) => void;
  onSelect: (selection: LineSelection | null) => void;
  onMemory: (choiceKey: string, memory: DiffViewMemory) => void;
  onChoices: (choiceKey: string, next: ColumnChoices) => void;
  onToggleViewed: (file: Wire.FileChangeDto, index: number) => void;
  onToggleCollapse: (file: Wire.FileChangeDto) => void;
  onResize: (path: string, px: number, commit: boolean) => void;
  onFocus: (path: string) => void;
  onDiffHandle: (path: string, diff: DiffViewHandle | null) => void;
}

/**
 * Memoized virtualized slot in `ColumnStrip`. Binds per-column callbacks from
 * stable strip-level handlers so sibling `FileColumn`s skip re-rendering when
 * an unrelated column changes focus, selection, or width.
 */
function ColumnStripSlotView({
  index,
  file,
  reviewId,
  snapshotId,
  root,
  round,
  openUnchanged,
  left,
  slotWidth,
  columnWidth,
  divider,
  collapsed,
  focused,
  mode,
  viewMode,
  wrap,
  options,
  selection,
  load,
  choiceKey,
  memory,
  choices,
  discussions,
  latestRound,
  onAction,
  onSelect,
  onMemory,
  onChoices,
  onToggleViewed,
  onToggleCollapse,
  onResize,
  onFocus,
  onDiffHandle,
}: ColumnStripSlotProps) {
  const path = file.path;

  const handleMemory = useCallback((next: DiffViewMemory) => onMemory(choiceKey, next), [choiceKey, onMemory]);
  const handleChoices = useCallback((next: ColumnChoices) => onChoices(choiceKey, next), [choiceKey, onChoices]);
  const handleToggleViewed = useCallback(() => onToggleViewed(file, index), [file, index, onToggleViewed]);
  const handleToggleCollapse = useCallback(() => onToggleCollapse(file), [file, onToggleCollapse]);
  const handleResize = useCallback((px: number, commit: boolean) => onResize(path, px, commit), [onResize, path]);
  const handleFocus = useCallback(() => onFocus(path), [onFocus, path]);
  const handleDiffRef = useCallback((diff: DiffViewHandle | null) => onDiffHandle(path, diff), [onDiffHandle, path]);

  return (
    <div className="review-slot" data-flip={path} style={{ left, width: slotWidth }}>
      {divider && (
        <div className="review-divider" aria-hidden="true" title={directoryOf(path) || 'Top level'}>
          <span className="review-divider__name">{directoryOf(path) || '/'}</span>
        </div>
      )}
      <FileColumn
        file={file}
        reviewId={reviewId}
        snapshotId={snapshotId}
        root={root}
        round={round}
        openUnchanged={openUnchanged}
        onAction={onAction}
        width={columnWidth}
        collapsed={collapsed}
        focused={focused}
        mode={mode}
        viewMode={viewMode}
        wrap={wrap}
        options={options}
        selection={selection}
        load={load}
        memory={memory}
        onMemory={handleMemory}
        choices={choices}
        onChoices={handleChoices}
        discussions={discussions}
        latestRound={latestRound}
        onSelect={onSelect}
        onToggleViewed={handleToggleViewed}
        onToggleCollapse={handleToggleCollapse}
        onResize={handleResize}
        onFocus={handleFocus}
        diffRef={handleDiffRef}
      />
    </div>
  );
}

export const ColumnStripSlot = memo(ColumnStripSlotView);
