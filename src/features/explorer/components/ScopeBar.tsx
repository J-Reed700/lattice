import { Folder, PanelLeft, SlidersHorizontal, X } from 'lucide-react';

import { SurfaceSwitch } from '@/components/SurfaceSwitch';
import { Button } from '@/components/ui/button';
import { useExplorerStore, type ExplorerRoot, type FolderIndexStatus } from '@/features/explorer/stores/explorerStore';

import { IndexStatusPill } from './IndexStatusPill';

export interface ScopeBarProps {
  root: ExplorerRoot;
  onClose: () => void;
  /**
   * True while closing: the index waits for its batch in flight and saves
   * before it lets go, which can take a moment on a slow model.
   */
  closing?: boolean;
  /** The folder's search index; no pill until the backend has said. */
  indexStatus?: FolderIndexStatus | null;
  onRebuildIndex?: () => void;
  onRetryIndex?: () => void;
  /** Opens the folder's settings: its space and system prompt. */
  onSettings?: () => void;
  /** Whether the folder tree is hidden; with `onToggleTree`, the bar offers the switch. */
  treeHidden?: boolean;
  onToggleTree?: () => void;
}

/**
 * The folder the Explorer and its chat are locked to. Uses calm `bg-surface`
 * with hairline border to sit naturally above the workspace without surface
 * inversion in light or dark themes.
 */
export function ScopeBar({
  root,
  onClose,
  closing = false,
  indexStatus,
  onRebuildIndex,
  onRetryIndex,
  onSettings,
  treeHidden = false,
  onToggleTree,
}: ScopeBarProps) {
  const openPath = useExplorerStore((state) => state.openPath);
  const line = useExplorerStore((state) => state.selection?.startLine ?? null);
  const divider = <span aria-hidden="true" className="h-4 w-px shrink-0 bg-border-subtle" />;
  return (
    // A container, so a narrow bar keeps its controls in reach: the folder's name gives way, the index
    // pill shortens to a word, and the switch and Close folder show only their icons. Whatever still
    // does not fit is clipped here, never drawn over the chat header beside the bar.
    <div className="@container flex h-11 min-w-0 shrink-0 items-center gap-1.5 overflow-hidden border-b border-border-subtle bg-surface px-3">
      {onToggleTree && (
        <button
          type="button"
          onClick={onToggleTree}
          aria-label={treeHidden ? 'Show folder tree' : 'Hide folder tree'}
          aria-pressed={!treeHidden}
          title={`${treeHidden ? 'Show' : 'Hide'} folder tree (⌘\\)`}
          className="-ml-0.5 inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-tertiary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary aria-pressed:bg-accent-muted aria-pressed:text-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <PanelLeft className="h-[15px] w-[15px]" strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}
      {onToggleTree && divider}
      <Folder className="h-3.5 w-3.5 shrink-0 text-text-muted @max-xl:hidden" strokeWidth={1.75} aria-hidden="true" />
      <p className="flex min-w-0 flex-1 items-baseline gap-2 overflow-hidden text-ui" title={root.root}>
        <span className="min-w-0 truncate font-medium text-text-primary @2xl:max-w-[16rem] @2xl:shrink-0">{root.name}</span>
        <span className="hidden min-w-0 flex-1 truncate text-xs text-text-muted @2xl:inline">{root.root}</span>
      </p>
      {indexStatus && (
        <>
          <IndexStatusPill status={indexStatus} onRebuild={() => onRebuildIndex?.()} onRetry={() => onRetryIndex?.()} />
          {divider}
        </>
      )}
      {onSettings && (
        <button
          type="button"
          onClick={onSettings}
          aria-label="Folder settings"
          title="Folder settings: space and system prompt"
          className="pressable inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-tertiary transition-[background-color,color,scale] duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <SlidersHorizontal className="h-[15px] w-[15px]" strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={onClose}
        disabled={closing}
        aria-busy={closing || undefined}
        className="@max-2xl:w-7 @max-2xl:px-0"
      >
        <X className="h-3.5 w-3.5 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
        <span className="@max-2xl:sr-only">{closing ? 'Closing…' : 'Close folder'}</span>
      </Button>
      {divider}
      <SurfaceSwitch current="explorer" target={{ root: root.root, path: openPath, line }} />
    </div>
  );
}
