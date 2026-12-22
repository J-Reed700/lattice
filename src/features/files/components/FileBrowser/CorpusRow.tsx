import { useState } from 'react';

import { Edit3, MoreHorizontal, Trash2 } from 'lucide-react';

import { formatDisplayPath, metaLine, nameShowsType } from '@/features/files/model/documentMetadata';
import { type DocumentMetadata } from '@/types/fileBrowser';

import { FileIcon } from './FileIcon';

export const ROW_HEIGHT = 56;

interface CorpusRowProps {
  doc: DocumentMetadata;
  isSelected: boolean;
  selectionActive: boolean;
  onClick: (_event: React.MouseEvent) => void;
  onDoubleClick: () => void;
  onToggleSelect: () => void;
  onContextMenu: (_event: React.MouseEvent) => void;
  onRename?: () => void;
  onDelete?: () => void;
  /** Extra left padding, in px, used by the tree view for depth. */
  indent?: number;
  /** Say which folder or site the document is in. Off where the list already shows it. */
  showLocation?: boolean;
}

/**
 * One document, one hairline row. No card, no badge: the file's own name and a
 * muted meta line carry everything. The icon and the name's extension say the
 * type, so the meta line adds it only for a name that does not. The checkbox occupies its column always and
 * only becomes visible on hover or when something is selected.
 */
export function CorpusRow({
  doc,
  isSelected,
  selectionActive,
  onClick,
  onDoubleClick,
  onToggleSelect,
  onContextMenu,
  onRename,
  onDelete,
  indent = 0,
  showLocation = true,
}: CorpusRowProps) {
  const [isHovering, setIsHovering] = useState(false);
  const showCheckbox = selectionActive || isHovering || isSelected;
  const sourceLocation = showLocation ? formatDisplayPath(doc.filePath) : null;
  const detailsLine = [sourceLocation, metaLine(doc, { includeType: !nameShowsType(doc) })].filter(Boolean).join(' · ');

  return (
    <div
      role="button"
      tabIndex={0}
      aria-selected={isSelected}
      onMouseEnter={() => setIsHovering(true)}
      onMouseLeave={() => setIsHovering(false)}
      onClick={onClick}
      onDoubleClick={onDoubleClick}
      onContextMenu={(event) => {
        event.preventDefault();
        onContextMenu(event);
      }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return;
        if (event.key === 'Enter') {
          event.preventDefault();
          onDoubleClick();
        } else if (event.key === ' ') {
          event.preventDefault();
          onToggleSelect();
        }
      }}
      className={`group flex cursor-pointer items-center gap-3 pr-3.5 transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring ${
        isSelected ? 'bg-accent-muted/70' : 'row-hover'
      }`}
      style={{ height: ROW_HEIGHT, paddingLeft: 12 + indent }}
    >
      <span
        role="checkbox"
        aria-checked={isSelected}
        aria-label={`Select ${doc.fileName}`}
        tabIndex={-1}
        onClick={(event) => {
          event.stopPropagation();
          onToggleSelect();
        }}
        className={`flex h-4 w-4 shrink-0 items-center justify-center rounded-[4px] border transition-opacity duration-fast ${
          showCheckbox ? 'opacity-100' : 'opacity-0 group-hover:opacity-100 group-focus-within:opacity-100'
        } ${
          isSelected ? 'border-accent bg-accent' : 'border-border-default bg-surface'
        }`}
      >
        {isSelected ? (
          <svg viewBox="0 0 12 12" className="h-2.5 w-2.5 text-accent-fg" aria-hidden="true">
            <path
              d="M2 6.5L5 9.5L10 3.5"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              fill="none"
            />
          </svg>
        ) : null}
      </span>

      <FileIcon file={doc} size={16} className="shrink-0" />

      <div className="flex min-w-0 flex-1 flex-col">
        <span className="truncate font-sans text-ui font-semibold tracking-[-0.01em] text-text-primary">
          {doc.fileName}
        </span>
        <span className="truncate text-xs tabular-nums text-text-muted" title={doc.filePath}>
          {detailsLine}
        </span>
      </div>

      <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity duration-fast group-hover:opacity-100 group-focus-within:opacity-100">
        {onRename ? (
          <RowAction label="Rename" onClick={onRename}>
            <Edit3 className="h-3.5 w-3.5" strokeWidth={1.75} />
          </RowAction>
        ) : null}
        {onDelete ? (
          <RowAction label="Delete" danger onClick={onDelete}>
            <Trash2 className="h-3.5 w-3.5" strokeWidth={1.75} />
          </RowAction>
        ) : null}
      </div>
      <button
        type="button"
        aria-label={`Actions for ${doc.fileName}`}
        onClick={event => { event.stopPropagation(); onContextMenu(event); }}
        onDoubleClick={event => event.stopPropagation()}
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-text-muted opacity-60 transition-[opacity,background-color,color] duration-fast group-hover:opacity-100 group-focus-within:opacity-100 hover:bg-surface-raised hover:text-text-primary hover:opacity-100 focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
      >
        <MoreHorizontal className="h-4 w-4" />
      </button>
    </div>
  );
}

function RowAction({
  label,
  onClick,
  danger,
  children,
}: {
  label: string;
  onClick: () => void;
  danger?: boolean;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={(event) => {
        event.stopPropagation();
        onClick();
      }}
      className={`flex h-7 w-7 items-center justify-center rounded-md text-text-muted transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
        danger
          ? 'hover:bg-danger-muted hover:text-danger-fg'
          : 'hover:bg-surface-raised hover:text-text-primary'
      }`}
    >
      {children}
    </button>
  );
}
