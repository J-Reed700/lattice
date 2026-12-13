import { type ReactNode, useState } from 'react';

export function formatInboxTime(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '';
  return date.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

interface InboxRowProps {
  icon: ReactNode;
  title: string;
  titleClassName: string;
  metaLine: string;
  preview?: string;
  isActive: boolean;
  onSelect: () => void;
  renderActions: (showActions: boolean) => ReactNode;
}

/**
 * Shared list-row shell for the References inbox (`PassageListItem` and
 * `ReferenceListItem`): raised active card, focus-within/hover action reveal,
 * and keyboard activation.
 */
export function InboxRow({
  icon,
  title,
  titleClassName,
  metaLine,
  preview,
  isActive,
  onSelect,
  renderActions,
}: InboxRowProps) {
  const [isHovering, setIsHovering] = useState(false);
  const [isFocusWithin, setIsFocusWithin] = useState(false);
  // Hidden actions must not be tab stops, but a keyboard user still has to be
  // able to reach them: focusing the row reveals them, exactly like hovering.
  const showActions = isHovering || isFocusWithin;

  return (
    <div
      role="button"
      tabIndex={0}
      aria-current={isActive ? 'page' : undefined}
      onMouseEnter={() => setIsHovering(true)}
      onMouseLeave={() => setIsHovering(false)}
      onFocus={() => setIsFocusWithin(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          setIsFocusWithin(false);
        }
      }}
      onClick={onSelect}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onSelect();
        }
      }}
      className={`group relative w-full cursor-pointer rounded-lg px-2.5 py-2 transition-[background-color,box-shadow] duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
        isActive
          ? 'bg-surface shadow-sm ring-1 ring-border-subtle dark:bg-surface-overlay'
          : 'row-hover'
      }`}
    >
      <div className="flex items-center gap-1.5">
        {icon}
        <span
          className={`min-w-0 flex-1 truncate font-sans text-ui tracking-[-0.01em] ${titleClassName}`}
          title={title}
        >
          {title}
        </span>
      </div>

      <p className="mt-1 truncate text-[11.5px] text-text-muted">{metaLine}</p>

      {preview && <p className="mt-0.5 truncate text-xs text-text-tertiary">{preview}</p>}

      <div
        className={`absolute right-1.5 top-1.5 flex items-center gap-0.5 rounded-md bg-surface px-0.5 shadow-2xs ring-1 ring-border-subtle transition-opacity duration-fast ${
          showActions ? 'opacity-100' : 'pointer-events-none opacity-0'
        }`}
        onClick={(e) => e.stopPropagation()}
      >
        {renderActions(showActions)}
      </div>
    </div>
  );
}
