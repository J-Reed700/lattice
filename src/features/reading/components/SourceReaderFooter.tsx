import type { ReactNode } from 'react';

import { Download, ExternalLink, Loader2 } from 'lucide-react';

interface SourceReaderFooterProps {
  canShowInFolder: boolean;
  onShowInFolder: () => void;
  platformRevealLabel: string;
  /** A web source that can be imported: show the scope picker and Import. */
  canImportUrl: boolean;
  importScopeSelect: ReactNode;
  isImportingUrl: boolean;
  onImportUrl: () => void;
  primaryActionLabel: string;
  onOpenPrimary: () => void;
}

/** The reader's action row: reveal the file, import a web source, open it outside. */
export const SourceReaderFooter = ({
  canShowInFolder,
  onShowInFolder,
  platformRevealLabel,
  canImportUrl,
  importScopeSelect,
  isImportingUrl,
  onImportUrl,
  primaryActionLabel,
  onOpenPrimary,
}: SourceReaderFooterProps) => (
  <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border-subtle px-5 py-2.5">
    <div>
      {canShowInFolder && (
        <button
          type="button"
          onClick={onShowInFolder}
          className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-[hsl(var(--text-secondary))] shadow-control transition-colors duration-fast hover:bg-surface-raised hover:text-[hsl(var(--text-primary))]"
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
          className="inline-flex flex-wrap items-center gap-1.5 rounded-lg border border-border-subtle bg-surface-sunken/70 p-0.5"
        >
          {importScopeSelect}
          <button
            type="button"
            onClick={onImportUrl}
            disabled={isImportingUrl}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border-subtle bg-surface px-2.5 text-xs font-medium text-[hsl(var(--text-primary))] shadow-2xs transition-colors duration-fast hover:bg-surface-raised disabled:cursor-not-allowed disabled:opacity-60"
          >
            {isImportingUrl ? <Loader2 size={14} className="animate-spin" /> : <Download size={14} />}
            <span>Import</span>
          </button>
        </div>
      )}

      <button
        type="button"
        onClick={onOpenPrimary}
        className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-[hsl(var(--action))] px-3.5 text-xs font-medium text-[hsl(var(--action-fg))] shadow-action transition-colors duration-fast hover:bg-[hsl(var(--action-hover))]"
      >
        <Download size={14} />
        <span>{primaryActionLabel}</span>
      </button>
    </div>
  </div>
);
