import { useState } from 'react';

import { AlertTriangle, ChevronDown, ChevronRight, GitMerge } from 'lucide-react';

import { Badge, Button, Input, Textarea } from '@/components/ui';

import type { SyncConflictDto, SyncConflictResolutionDto } from '../api/client';

export interface SyncConflictListProps {
  conflicts: SyncConflictDto[];
  resolvingId: number | null;
  onResolve: (params: {
    conflictId: number;
    resolution: SyncConflictResolutionDto;
    mergedTitle?: string | null;
    mergedContent?: string | null;
  }) => void;
}

interface ConflictCardProps {
  conflict: SyncConflictDto;
  isResolving: boolean;
  onResolve: SyncConflictListProps['onResolve'];
}

function ConflictCard({ conflict, isResolving, onResolve }: ConflictCardProps) {
  const [expanded, setExpanded] = useState(false);
  const [merging, setMerging] = useState(false);
  const [mergedTitle, setMergedTitle] = useState(
    conflict.localTitle ?? conflict.remoteTitle ?? '',
  );
  const [mergedContent, setMergedContent] = useState(
    [conflict.localContent, conflict.remoteContent]
      .filter((part): part is string => Boolean(part?.trim()))
      .join('\n\n---\n\n'),
  );

  const handleMergeSubmit = () => {
    if (!mergedContent.trim()) return;
    onResolve({
      conflictId: conflict.id,
      resolution: 'resolved_merge',
      mergedTitle: mergedTitle.trim() || null,
      mergedContent,
    });
    setMerging(false);
  };

  return (
    <li className="flex flex-col gap-3 rounded-lg border border-border-subtle bg-surface-sunken/50 p-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 items-start gap-2">
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 h-4 w-4 shrink-0 text-warning-fg"
          />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <span className="truncate font-mono text-xs font-medium text-text-primary">
                {conflict.path}
              </span>
              <Badge variant="outline">Conflict #{conflict.id}</Badge>
            </div>
            <p className="mt-0.5 text-xs text-text-muted">
              Server v{conflict.serverVersion ?? '?'} vs. local base v
              {conflict.incomingBaseVersion ?? '?'} · detected {conflict.createdAt}
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => setExpanded((prev) => !prev)}
            aria-expanded={expanded}
          >
            {expanded ? (
              <ChevronDown aria-hidden="true" className="h-3.5 w-3.5" />
            ) : (
              <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" />
            )}
            Details
          </Button>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={isResolving}
            onClick={() =>
              onResolve({
                conflictId: conflict.id,
                resolution: 'resolved_local',
              })
            }
          >
            Keep Local
          </Button>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={isResolving}
            onClick={() =>
              onResolve({
                conflictId: conflict.id,
                resolution: 'resolved_remote',
              })
            }
          >
            Keep Remote
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={isResolving}
            onClick={() => {
              setExpanded(true);
              setMerging((prev) => !prev);
            }}
          >
            <GitMerge aria-hidden="true" className="h-3.5 w-3.5" />
            Merge
          </Button>
        </div>
      </div>

      {expanded && (
        <div className="grid gap-2 border-t border-border-subtle pt-2.5 md:grid-cols-2">
          <div className="flex flex-col gap-1 rounded-md border border-border-subtle bg-surface p-2.5">
            <span className="text-[11px] font-medium uppercase tracking-wide text-text-muted">
              Local version (base v{conflict.incomingBaseVersion ?? '?'})
            </span>
            {conflict.localTitle && (
              <p className="text-xs font-medium text-text-primary">{conflict.localTitle}</p>
            )}
            <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-words font-mono text-xs text-text-secondary">
              {conflict.localContent ?? 'No local preview captured.'}
            </pre>
          </div>
          <div className="flex flex-col gap-1 rounded-md border border-border-subtle bg-surface p-2.5">
            <span className="text-[11px] font-medium uppercase tracking-wide text-text-muted">
              Remote version (server v{conflict.serverVersion ?? '?'})
            </span>
            {conflict.remoteTitle && (
              <p className="text-xs font-medium text-text-primary">{conflict.remoteTitle}</p>
            )}
            <pre className="max-h-36 overflow-auto whitespace-pre-wrap break-words font-mono text-xs text-text-secondary">
              {conflict.remoteContent ?? 'No remote preview captured.'}
            </pre>
          </div>
        </div>
      )}

      {merging && (
        <div className="flex flex-col gap-2 border-t border-border-subtle pt-2.5">
          <Input
            label="Merged title"
            value={mergedTitle}
            disabled={isResolving}
            onChange={(event) => setMergedTitle(event.target.value)}
            placeholder="Note title"
          />
          <Textarea
            label="Merged content"
            value={mergedContent}
            disabled={isResolving}
            rows={5}
            onChange={(event) => setMergedContent(event.target.value)}
            placeholder="Write the resolved content to encrypt and sync..."
          />
          <div className="flex items-center gap-2">
            <Button
              type="button"
              size="sm"
              disabled={isResolving || !mergedContent.trim()}
              onClick={handleMergeSubmit}
            >
              {isResolving ? 'Saving…' : 'Save Merged Resolution'}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={isResolving}
              onClick={() => setMerging(false)}
            >
              Cancel
            </Button>
          </div>
        </div>
      )}
    </li>
  );
}

export function SyncConflictList({ conflicts, resolvingId, onResolve }: SyncConflictListProps) {
  if (conflicts.length === 0) {
    return (
      <p className="text-xs text-text-muted">
        No unresolved conflicts. Divergent edits across devices will appear here for review.
      </p>
    );
  }

  return (
    <ul aria-label="Sync conflicts" className="flex flex-col gap-2.5">
      {conflicts.map((conflict) => (
        <ConflictCard
          key={conflict.id}
          conflict={conflict}
          isResolving={resolvingId === conflict.id}
          onResolve={onResolve}
        />
      ))}
    </ul>
  );
}
