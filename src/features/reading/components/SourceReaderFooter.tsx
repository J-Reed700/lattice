import type { ReactNode } from 'react';

import { Download, ExternalLink, FolderTree, Loader2 } from 'lucide-react';

interface SourceReaderFooterProps {
  canShowInFolder: boolean;
  onShowInFolder: () => void;
  platformRevealLabel: string;
  /** Jump to Folder Explorer on this source's root/path/line when capability-enabled. */
  canOpenInExplorer?: boolean;
  onOpenInExplorer?: () => void;
  /** A web source that can be imported: show the scope picker and Import. */
  canImportUrl: boolean;
  importScopeSelect: ReactNode;
  isImportingUrl: boolean;
  onImportUrl: () => void;
  primaryActionLabel: string;
  onOpenPrimary: () => void;
  /** Hide the default vault/external primary action when replaced by Open in Explorer. */
  showPrimaryAction?: boolean;
}

/** The reader's action row: reveal the file, import a web source, open in Explorer or outside. */
export const SourceReaderFooter = ({
  canShowInFolder,
  onShowInFolder,
  platformRevealLabel,
  canOpenInExplorer = false,
  onOpenInExplorer,
  canImportUrl,
  importScopeSelect,
  isImportingUrl,
  onImportUrl,
  primaryActionLabel,
  onOpenPrimary,
  showPrimaryAction = true,
}: SourceReaderFooterProps) => (
  <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border-subtle px-5 py-2.5">
    <div>
      {canShowInFolder && (
        <button
          type="button"
          onClick={onShowInFolder}
          className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-ui font-medium text-text-secondary shadow-control transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <ExternalLink size={14} />
          <span>{platformRevealLabel}</span>
        </button>
      )}
    </div>

    <div className="ml-auto flex flex-wrap items-center gap-2">
      {canImportUrl && (
        <div
          role="group"
          aria-label="Import web source"
          className="inline-flex h-8 items-center gap-1 rounded-lg border border-border-default bg-surface-sunken/70 pl-2.5 pr-0.5"
        >
          {importScopeSelect}
          <button
            type="button"
            onClick={onImportUrl}
            disabled={isImportingUrl}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border-subtle bg-surface px-2.5 text-xs font-medium text-text-primary shadow-2xs transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60"
          >
            {isImportingUrl ? <Loader2 size={13} className="animate-spin" /> : <Download size={13} />}
            <span>Import</span>
          </button>
        </div>
      )}

      {canOpenInExplorer && onOpenInExplorer && (
        <button
          type="button"
          onClick={onOpenInExplorer}
          className={
            showPrimaryAction
              ? 'inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-ui font-medium text-text-primary shadow-control transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring'
              : 'inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring'
          }
        >
          <FolderTree size={14} />
          <span>Open in Explorer</span>
        </button>
      )}

      {showPrimaryAction && (
        <button
          type="button"
          onClick={onOpenPrimary}
          className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <ExternalLink size={14} />
          <span>{primaryActionLabel}</span>
        </button>
      )}
    </div>
  </div>
);
