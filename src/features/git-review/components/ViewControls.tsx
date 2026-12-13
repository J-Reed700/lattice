import { FoldHorizontal, WrapText } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';

import { IconButton } from '@/components/ui/IconButton';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { NumberStepper } from '@/components/ui/number-stepper';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { cn } from '@/lib/utils';

import { WHITESPACE_PRESETS, whitespacePresetFor } from '../model/diffOptions';
import { shortcutFor } from '../model/keymap';
import {
  DEFAULT_UNIFIED_PX,
  MAX_COLUMN_PX,
  MIN_COLUMN_PX,
  useReviewViewStore,
  type ColumnOrder,
  type ColumnWidth,
  type DiffMode,
} from '../stores/reviewViewStore';

const DIFF_MODES: ReadonlyArray<{ id: DiffMode; label: string }> = [
  { id: 'unified', label: 'Unified' },
  { id: 'split', label: 'Split' },
];

const ORDERS: ReadonlyArray<{ value: ColumnOrder; label: string }> = [
  { value: 'tree', label: 'Tree order' },
  { value: 'largest', label: 'Largest first' },
  { value: 'discussions', label: 'Discussions first' },
  { value: 'unviewed', label: 'Unviewed first' },
];

type WidthChoice = 'fit-1' | 'fit-2' | 'fit-3' | 'px';

const WIDTHS: ReadonlyArray<{ value: WidthChoice; label: string }> = [
  { value: 'fit-1', label: 'Fit 1 column' },
  { value: 'fit-2', label: 'Fit 2 columns' },
  { value: 'fit-3', label: 'Fit 3 columns' },
  { value: 'px', label: 'Fixed width' },
];

const SELECT_CLASS =
  'h-7 w-auto min-w-0 gap-1 rounded-md border-border-subtle bg-transparent px-2 text-xs text-text-secondary shadow-none hover:border-border-default hover:bg-surface-raised hover:text-text-primary';
const DIVIDER = <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle" />;
/** A column's width steps by this much with the stepper's arrows. */
const WIDTH_STEP_PX = 40;

const choiceOf = (width: ColumnWidth): WidthChoice => (width.kind === 'px' ? 'px' : `fit-${width.across}`);

function widthFor(choice: WidthChoice, current: ColumnWidth): ColumnWidth {
  switch (choice) {
    case 'fit-1':
      return { kind: 'fit', across: 1 };
    case 'fit-2':
      return { kind: 'fit', across: 2 };
    case 'fit-3':
      return { kind: 'fit', across: 3 };
    case 'px':
      return { kind: 'px', px: current.kind === 'px' ? current.px : DEFAULT_UNIFIED_PX };
  }
}

/**
 * How the columns read: unified or split, wrapped or not, how wide they are,
 * what whitespace counts, in which order they come. Presentation only: the
 * diff's content comes from the backend, and these reorder or resize it.
 */
export function ViewControls({ className }: { className?: string }) {
  const view = useReviewViewStore(
    useShallow((state) => ({
      diffMode: state.diffMode,
      setDiffMode: state.setDiffMode,
      wrap: state.wrap,
      toggleWrap: state.toggleWrap,
      diffOptions: state.diffOptions,
      setDiffOptions: state.setDiffOptions,
      defaultWidth: state.defaultWidth,
      setDefaultWidth: state.setDefaultWidth,
      columnOrder: state.columnOrder,
      setColumnOrder: state.setColumnOrder,
      autoCollapseViewed: state.autoCollapseViewed,
      setAutoCollapseViewed: state.setAutoCollapseViewed,
    })),
  );

  return (
    <div role="group" aria-label="View" className={cn('review-view-controls flex flex-wrap items-center gap-1.5', className)}>
      <NavigationTabs<DiffMode>
        label="Diff layout"
        appearance="segmented"
        value={view.diffMode}
        options={DIFF_MODES}
        onValueChange={view.setDiffMode}
      />
      {DIVIDER}
      <div className="flex items-center gap-0.5">
        <IconButton
          label="Wrap lines"
          shortcut={shortcutFor('toggleWrap')}
          active={view.wrap}
          aria-pressed={view.wrap}
          onClick={view.toggleWrap}
        >
          <WrapText />
        </IconButton>
        <IconButton
          label="Collapse viewed columns"
          active={view.autoCollapseViewed}
          aria-pressed={view.autoCollapseViewed}
          onClick={() => view.setAutoCollapseViewed(!view.autoCollapseViewed)}
        >
          <FoldHorizontal />
        </IconButton>
      </div>
      {DIVIDER}

      <Select
        value={choiceOf(view.defaultWidth)}
        onValueChange={(value) => {
          const choice = WIDTHS.find((width) => width.value === value);
          if (choice) view.setDefaultWidth(widthFor(choice.value, view.defaultWidth));
        }}
      >
        <SelectTrigger aria-label="Column width" className={SELECT_CLASS}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {WIDTHS.map((width) => (
            <SelectItem key={width.value} value={width.value}>
              {width.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {view.defaultWidth.kind === 'px' && (
        <NumberStepper
          size="sm"
          aria-label="Column width in pixels"
          decrementLabel="Narrower columns"
          incrementLabel="Wider columns"
          suffix="px"
          min={MIN_COLUMN_PX}
          max={MAX_COLUMN_PX}
          step={WIDTH_STEP_PX}
          value={view.defaultWidth.px}
          onValueChange={(px) => view.setDefaultWidth({ kind: 'px', px })}
        />
      )}

      <Select
        value={whitespacePresetFor(view.diffOptions).id}
        onValueChange={(id) => {
          const preset = WHITESPACE_PRESETS.find((candidate) => candidate.id === id);
          if (preset) view.setDiffOptions(preset.options);
        }}
      >
        <SelectTrigger aria-label="Whitespace" className={SELECT_CLASS}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {WHITESPACE_PRESETS.map((preset) => (
            <SelectItem key={preset.id} value={preset.id}>
              {preset.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>

      <Select
        value={view.columnOrder}
        onValueChange={(value) => {
          const order = ORDERS.find((candidate) => candidate.value === value);
          if (order) view.setColumnOrder(order.value);
        }}
      >
        <SelectTrigger aria-label="Column order" className={SELECT_CLASS}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {ORDERS.map((order) => (
            <SelectItem key={order.value} value={order.value}>
              {order.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}
