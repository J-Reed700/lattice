import { FoldHorizontal, WrapText } from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';

import { IconButton } from '@/components/ui/IconButton';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { NumberStepper } from '@/components/ui/number-stepper';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { reviewSourceKindOf, type DomainComparisonSpecDto, type ReviewSourceKindDto } from '../api/reviewTypes';
import { defaultViewModeFor, isGitSource, isSingleDocumentReview } from '../model/contentKind';
import { WHITESPACE_PRESETS, whitespacePresetFor } from '../model/diffOptions';
import { shortcutFor } from '../model/keymap';
import {
  DEFAULT_UNIFIED_PX,
  MAX_COLUMN_PX,
  MIN_COLUMN_PX,
  useReviewViewStore,
  type ColumnOrder,
  type ColumnViewMode,
  type ColumnWidth,
  type DiffMode,
} from '../stores/reviewViewStore';

const LEGACY_DIFF_MODES: ReadonlyArray<{ id: DiffMode; label: string }> = [
  { id: 'unified', label: 'Unified' },
  { id: 'split', label: 'Split' },
];

const SINGLE_DOC_MODES: ReadonlyArray<{ id: ColumnViewMode; label: string }> = [
  { id: 'document', label: 'Document' },
  { id: 'unified', label: 'Diff' },
];

const NON_GIT_COMPARISON_MODES: ReadonlyArray<{ id: ColumnViewMode; label: string }> = [
  { id: 'redline', label: 'Redline' },
  { id: 'unified', label: 'Unified' },
  { id: 'split', label: 'Split' },
];

const GIT_COMPARISON_MODES: ReadonlyArray<{ id: ColumnViewMode; label: string }> = [
  { id: 'unified', label: 'Unified' },
  { id: 'split', label: 'Split' },
  { id: 'redline', label: 'Redline' },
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
const DIVIDER = <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle @max-3xl:hidden" />;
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

export interface ViewControlsProps {
  /** Active review, used to tailor view modes (Document/Diff, Redline/Unified/Split). */
  review?: Wire.GitReviewDto;
  /** Path of the active/focused file so the default mode matches ColumnStrip's `defaultViewModeFor`. */
  activePath?: string | null;
  className?: string;
}

/**
 * How the columns read: document, redline, unified or split, wrapped or not,
 * how wide they are, what whitespace counts, in which order they come.
 */
export function ViewControls({ review, activePath = null, className }: ViewControlsProps) {
  const view = useReviewViewStore(
    useShallow((state) => ({
      diffMode: state.diffMode,
      setDiffMode: state.setDiffMode,
      reviewModes: state.reviewModes,
      setReviewMode: state.setReviewMode,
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

  const comparison = review ? (review.comparison as DomainComparisonSpecDto) : null;
  const sourceKind = comparison
    ? reviewSourceKindOf({
        sourceKind: (review as { sourceKind?: ReviewSourceKindDto } | undefined)?.sourceKind,
        comparison,
      })
    : null;
  const singleDoc = comparison !== null && isSingleDocumentReview(comparison);
  const gitSource = sourceKind === null || isGitSource(sourceKind);

  const reviewOverride = review ? view.reviewModes[review.id] : undefined;
  const computedDefault: ColumnViewMode =
    comparison && activePath
      ? defaultViewModeFor({ comparison, path: activePath, storedDiffMode: view.diffMode })
      : singleDoc
        ? 'document'
        : !gitSource
          ? 'redline'
          : view.diffMode;
  const modeSwitcher = review ? (
    singleDoc ? (
      <NavigationTabs<ColumnViewMode>
        label="Diff layout"
        appearance="segmented"
        value={reviewOverride === 'unified' ? 'unified' : 'document'}
        options={SINGLE_DOC_MODES}
        onValueChange={(next) => view.setReviewMode(review.id, next)}
      />
    ) : !gitSource ? (
      <NavigationTabs<ColumnViewMode>
        label="Diff layout"
        appearance="segmented"
        value={reviewOverride ?? computedDefault}
        options={NON_GIT_COMPARISON_MODES}
        onValueChange={(next) => view.setReviewMode(review.id, next)}
      />
    ) : (
      <NavigationTabs<ColumnViewMode>
        label="Diff layout"
        appearance="segmented"
        value={reviewOverride ?? computedDefault}
        options={GIT_COMPARISON_MODES}
        onValueChange={(next) => {
          view.setReviewMode(review.id, next);
          if (next === 'unified' || next === 'split') view.setDiffMode(next);
        }}
      />
    )
  ) : (
    <NavigationTabs<DiffMode>
      label="Diff layout"
      appearance="segmented"
      value={view.diffMode}
      options={LEGACY_DIFF_MODES}
      onValueChange={view.setDiffMode}
    />
  );

  return (
    <div role="group" aria-label="View" className={cn('review-view-controls flex flex-wrap items-center gap-1.5', className)}>
      {modeSwitcher}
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

      {!singleDoc && (
        <Select
          value={whitespacePresetFor(view.diffOptions).id}
          onValueChange={(id) => {
            const preset = WHITESPACE_PRESETS.find((candidate) => candidate.id === id);
            if (preset) view.setDiffOptions(preset.options);
          }}
        >
          <SelectTrigger
            aria-label="Whitespace"
            title={whitespacePresetFor(view.diffOptions).label}
            className={cn(SELECT_CLASS, '@max-5xl:max-w-28 @max-3xl:max-w-20 [&>span]:block [&>span]:truncate')}
          >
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
      )}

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
