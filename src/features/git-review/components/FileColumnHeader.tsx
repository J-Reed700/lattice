import { ChevronsLeftRight, Copy, FolderOpen, GitBranch, History, MessageSquare, MoreHorizontal, Save, UnfoldVertical } from 'lucide-react';
import { useNavigate } from 'react-router';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { StatusBadge } from './StatusBadge';
import { lineStats, plural } from '../model/format';
import { explorerPath } from '../model/selectionActions';

import type { ColumnChoices } from './FileColumnBody';

/** Explorer at the repository, showing the file unless this change deleted it (then there is no file to show). */
export function explorerLink(root: string, file: Wire.FileChangeDto, line: number | null = null): string {
  return explorerPath(root, file.status === 'deleted' ? null : file.path, line);
}

/** A path with its directory shortened from the right and its name kept whole. */
export function PathLabel({ path, className }: { path: string; className?: string }) {
  const cut = path.lastIndexOf('/');
  return (
    <span className={cn('review-path', className)} title={path}>
      {cut >= 0 && <span className="review-path__directory">{path.slice(0, cut + 1)}</span>}
      <span className="review-path__name">{path.slice(cut + 1)}</span>
    </span>
  );
}

export interface ColumnFlag {
  text: string;
  title: string;
}

export interface FileColumnHeaderProps {
  file: Wire.FileChangeDto;
  root: string | null;
  added: number | null;
  removed: number | null;
  tangentCount: number;
  dirty: boolean;
  saving: boolean;
  onSave: () => void;
  hasText: boolean;
  oneSided: string | null;
  wholeFile: boolean;
  comparing: boolean;
  earlierRounds: readonly number[];
  flags: readonly ColumnFlag[];
  onToggleViewed: () => void;
  onToggleCollapse: () => void;
  onChoose: (choice: Partial<ColumnChoices>) => void;
}

export function FileColumnHeader({
  file,
  root,
  added,
  removed,
  tangentCount,
  dirty,
  saving,
  onSave,
  hasText,
  oneSided,
  wholeFile,
  comparing,
  earlierRounds,
  flags,
  onToggleViewed,
  onToggleCollapse,
  onChoose,
}: FileColumnHeaderProps) {
  const navigate = useNavigate();

  return (
    <header className="review-column__header">
      <input
        type="checkbox"
        className="review-column__viewed"
        checked={file.viewed === 'yes'}
        onChange={onToggleViewed}
        aria-label={`Viewed: ${file.path}`}
        title="Viewed (v)"
      />
      <div className="review-column__title" title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}>
        {file.oldPath && (
          <>
            <PathLabel path={file.oldPath} className="review-path--old" />
            <span aria-hidden="true" className="shrink-0 text-text-muted">
              →
            </span>
          </>
        )}
        <PathLabel path={file.path} />
      </div>
      {dirty && (
        <span
          role="img"
          aria-label="Unsaved changes"
          title="Unsaved changes"
          className="h-2 w-2 shrink-0 rounded-full bg-accent"
        />
      )}
      <StatusBadge status={file.status} />
      {file.similarity !== null && <span className="review-column__stat">{file.similarity}%</span>}
      {added !== null && removed !== null && <span className="review-column__stat">{lineStats(added, removed)}</span>}
      {file.openDiscussions > 0 && (
        <span
          className="review-column__stat inline-flex items-center gap-0.5"
          title={plural(file.openDiscussions, 'open discussion', 'open discussions')}
          role="img"
          aria-label={plural(file.openDiscussions, 'open discussion', 'open discussions')}
        >
          <MessageSquare aria-hidden="true" className="h-3 w-3" />
          {file.openDiscussions}
        </span>
      )}
      {tangentCount > 0 && (
        <span
          className="review-column__stat inline-flex items-center gap-0.5"
          title={plural(tangentCount, 'tangent', 'tangents')}
          role="img"
          aria-label={plural(tangentCount, 'tangent', 'tangents')}
        >
          <GitBranch aria-hidden="true" className="h-3 w-3" />
          {tangentCount}
        </span>
      )}
      {dirty && (
        <IconButton label={`Save ${file.path}`} shortcut="⌘S" disabled={saving} onClick={onSave}>
          <Save aria-hidden="true" />
        </IconButton>
      )}
      <Menu
        label={`Actions for ${file.path}`}
        trigger={
          <IconButton label={`Actions for ${file.path}`}>
            <MoreHorizontal aria-hidden="true" />
          </IconButton>
        }
      >
        <MenuItem
          onSelect={() => void navigator.clipboard?.writeText(file.path).catch(() => toast.error("Couldn't copy the path"))}
        >
          <Copy aria-hidden="true" />
          Copy path
        </MenuItem>
        <MenuItem disabled={root === null} onSelect={() => void navigate(explorerLink(root ?? '', file))}>
          <FolderOpen aria-hidden="true" />
          Open in Explorer
        </MenuItem>
        <MenuSeparator />
        <MenuItem onSelect={onToggleCollapse}>
          <ChevronsLeftRight aria-hidden="true" />
          Collapse column
        </MenuItem>
        <MenuItem disabled={!hasText || oneSided !== null} onSelect={() => onChoose({ wholeFile: !wholeFile })}>
          <UnfoldVertical aria-hidden="true" />
          {wholeFile ? 'Fold unchanged lines' : 'Show whole file'}
        </MenuItem>
        {earlierRounds.length > 0 && (
          <>
            <MenuSeparator />
            {earlierRounds.map((round) => (
              <MenuItem key={round} onSelect={() => onChoose({ since: round })}>
                <History aria-hidden="true" />
                Compare with round {round}
              </MenuItem>
            ))}
            {comparing && <MenuItem onSelect={() => onChoose({ since: null })}>Back to this round</MenuItem>}
          </>
        )}
      </Menu>
      {(oneSided || flags.length > 0) && (
        <div className="review-column__flags">
          {oneSided && (
            <span
              className="review-column__flag"
              title={file.status === 'added' ? 'Only the new version is shown' : 'Only the old version is shown'}
            >
              {oneSided}
            </span>
          )}
          {flags.map((flag) => (
            <span key={flag.text} className="review-column__flag" title={flag.title}>
              {flag.text}
            </span>
          ))}
        </div>
      )}
    </header>
  );
}
