import { useEffect, useRef } from 'react';

import { Copy, Eye, FolderOpen, FolderTree } from 'lucide-react';

import {
  useRevealCorpusEntryMutation,
  type CorpusEntryDto,
  type CorpusSourceDto,
} from '@/features/corpus';
import { toast } from '@/stores/toastStore';

interface CorpusContextMenuProps {
  source: CorpusSourceDto;
  entry: CorpusEntryDto;
  position: { x: number; y: number };
  onClose: () => void;
  onPreview?: (_entry: CorpusEntryDto) => void;
  onOpenInExplorer?: (_rootPath: string, _entryPath?: string) => void;
}

const errorMessage = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

/**
 * Capability-gated context menu for entries inside a `CorpusSource`.
 * Never exposes vault mutations (rename, delete, collections, spaces)
 * unless advertised by `source.capabilities`.
 */
export function CorpusContextMenu({
  source,
  entry,
  position,
  onClose,
  onPreview,
  onOpenInExplorer,
}: CorpusContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const revealMutation = useRevealCorpusEntryMutation();

  useEffect(() => {
    function handleClickOutside(event: MouseEvent) {
      if (event.target instanceof Node && menuRef.current && !menuRef.current.contains(event.target)) {
        onClose();
      }
    }
    function handleEscape(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        onClose();
      }
    }

    document.addEventListener('mousedown', handleClickOutside);
    document.addEventListener('keydown', handleEscape);
    return () => {
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleEscape);
    };
  }, [onClose]);

  useEffect(() => {
    if (!menuRef.current) return;
    const rect = menuRef.current.getBoundingClientRect();
    let adjustedX = position.x;
    let adjustedY = position.y;
    if (position.x + rect.width > window.innerWidth) {
      adjustedX = Math.max(8, window.innerWidth - rect.width - 8);
    }
    if (position.y + rect.height > window.innerHeight) {
      adjustedY = Math.max(8, window.innerHeight - rect.height - 8);
    }
    menuRef.current.style.left = `${adjustedX}px`;
    menuRef.current.style.top = `${adjustedY}px`;
  }, [position]);

  const canPreview = source.capabilities.readable && entry.kind === 'file' && Boolean(onPreview);
  const canOpenInExplorer = Boolean(
    source.capabilities.openInExplorer && source.rootPath && onOpenInExplorer,
  );
  const canReveal = source.capabilities.revealInFileManager;

  const platformRevealLabel =
    typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform)
      ? 'Reveal in Finder'
      : typeof navigator !== 'undefined' && /Win/i.test(navigator.platform)
        ? 'Show in Explorer'
        : 'Show in file manager';

  const copyTarget = source.rootPath
    ? `${source.rootPath.replace(/[/\\]+$/, '')}/${entry.path.replace(/^\/+/, '')}`
    : entry.path;

  const handleReveal = async () => {
    try {
      await revealMutation.mutateAsync({ sourceId: source.id, path: entry.path });
    } catch (error) {
      toast.error(`Couldn't ${platformRevealLabel.toLowerCase()}`, {
        message: errorMessage(error),
      });
    }
    onClose();
  };

  const handleCopyPath = async () => {
    try {
      await navigator.clipboard.writeText(copyTarget);
    } catch (error) {
      console.error('Failed to copy path:', error);
    }
    onClose();
  };

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label="Workspace entry actions"
      style={{ left: position.x, top: position.y }}
      className="fixed z-50 max-h-[calc(100vh-16px)] min-w-[208px] overflow-y-auto rounded-xl border border-border-default bg-surface-overlay p-1 shadow-lg"
    >
      {canPreview ? (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            onPreview?.(entry);
            onClose();
          }}
          className="flex h-7 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-[15px]"
        >
          <span className="shrink-0 opacity-80">
            <Eye className="h-4 w-4" />
          </span>
          <span>Preview in Reader</span>
        </button>
      ) : null}

      {canOpenInExplorer ? (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            if (source.rootPath) {
              onOpenInExplorer?.(source.rootPath, entry.kind === 'file' ? entry.path : undefined);
            }
            onClose();
          }}
          className="flex h-7 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-[15px]"
        >
          <span className="shrink-0 opacity-80">
            <FolderTree className="h-4 w-4" />
          </span>
          <span>Open in Explorer</span>
        </button>
      ) : null}

      {canReveal ? (
        <button
          type="button"
          role="menuitem"
          onClick={() => {
            void handleReveal();
          }}
          className="flex h-7 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-[15px]"
        >
          <span className="shrink-0 opacity-80">
            <FolderOpen className="h-4 w-4" />
          </span>
          <span>{platformRevealLabel}</span>
        </button>
      ) : null}

      {canPreview || canOpenInExplorer || canReveal ? (
        <div className="my-1 h-px bg-border-subtle" role="separator" />
      ) : null}

      <button
        type="button"
        role="menuitem"
        onClick={() => {
          void handleCopyPath();
        }}
        className="flex h-7 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring [&_svg]:size-[15px]"
      >
        <span className="shrink-0 opacity-80">
          <Copy className="h-4 w-4" />
        </span>
        <span>Copy path</span>
      </button>
    </div>
  );
}
