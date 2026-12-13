import { useState, type FormEvent } from 'react';

import { FolderOpen, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { useAppNavigate } from '@/hooks/useAppNavigate';

import { LensPicker } from './LensPicker';
import { useCreateReview } from '../api/queries';
import {
  DEFAULT_REVIEW_LENS,
  type DomainComparisonSpecDto,
  type ReviewLensDto,
} from '../api/reviewTypes';
import { useFilePickers } from '../hooks/useFilePickers';
import { baseName } from '../model/comparison';
import { reviewPath } from '../model/paths';

type FolderMode = 'baseline' | 'compare';

const FOLDER_MODES: ReadonlyArray<{ id: FolderMode; label: string }> = [
  { id: 'baseline', label: 'Review a folder' },
  { id: 'compare', label: 'Compare two folders' },
];

const normalizePath = (value: string): string => value.trim().replace(/[\\/]+$/, '');

interface FolderFieldProps {
  label: string;
  path: string | null;
  onChange: (next: string | null) => void;
  onPick: () => Promise<void>;
  picking: boolean;
  disabled: boolean;
}

function FolderField({ label, path, onChange, onPick, picking, disabled }: FolderFieldProps) {
  return (
    <div className="space-y-1.5 rounded-lg border border-border-subtle bg-surface-sunken/40 p-3">
      <span className="block text-xs font-medium text-text-secondary">{label}</span>
      {path ? (
        <div className="flex items-center gap-2 rounded-md border border-border-subtle bg-surface px-2.5 py-2">
          <FolderOpen className="h-4 w-4 shrink-0 text-accent" aria-hidden="true" />
          <div className="min-w-0 flex-1">
            <p className="truncate text-ui font-medium text-text-primary">{baseName(path)}</p>
            <p className="truncate text-xs text-text-muted">{path}</p>
          </div>
          <button
            type="button"
            disabled={disabled}
            aria-label={`Clear ${label}`}
            onClick={() => onChange(null)}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-text-muted hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      ) : (
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={disabled || picking}
          onClick={() => void onPick()}
          className="w-full justify-start"
        >
          <FolderOpen className="h-4 w-4" aria-hidden="true" />
          {picking ? 'Choosing folder…' : `Choose ${label.toLowerCase()}…`}
        </Button>
      )}
    </div>
  );
}

export interface FolderReviewDialogProps {
  onClose: () => void;
}

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/**
 * Start a Git-less folder review: either snapshot a folder as a baseline and
 * track revisions across rounds, or compare two folders directly.
 */
export function FolderReviewDialog({ onClose }: FolderReviewDialogProps) {
  const navigate = useAppNavigate();
  const createReview = useCreateReview();
  const { pickFolder, picking } = useFilePickers();
  const [mode, setMode] = useState<FolderMode>('baseline');
  const [rootFolder, setRootFolder] = useState<string | null>(null);
  const [baseFolder, setBaseFolder] = useState<string | null>(null);
  const [headFolder, setHeadFolder] = useState<string | null>(null);
  const [lens, setLens] = useState<ReviewLensDto>(DEFAULT_REVIEW_LENS);
  const [title, setTitle] = useState('');
  const [submitError, setSubmitError] = useState<string | null>(null);

  const busy = createReview.isPending;
  const identical =
    mode === 'compare' &&
    baseFolder !== null &&
    headFolder !== null &&
    normalizePath(baseFolder) === normalizePath(headFolder);
  const ready =
    mode === 'baseline'
      ? rootFolder !== null
      : baseFolder !== null && headFolder !== null && !identical;

  const pickInto = async (setter: (next: string) => void) => {
    const folder = await pickFolder();
    if (folder) setter(folder);
  };

  const defaultTitle =
    mode === 'baseline'
      ? rootFolder
        ? baseName(rootFolder)
        : 'e.g. Manuscript drafts'
      : baseFolder && headFolder
        ? `${baseName(baseFolder)} → ${baseName(headFolder)}`
        : 'e.g. Proposal v1 → Proposal v2';

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready || busy) return;
    setSubmitError(null);
    const comparison: DomainComparisonSpecDto =
      mode === 'baseline'
        ? { mode: 'folder_baseline', root: rootFolder ?? '' }
        : { mode: 'folder_comparison', baseRoot: baseFolder ?? '', headRoot: headFolder ?? '' };
    const trimmedTitle = title.trim();
    const isDefaultLens = lens.kind === 'auto' && !lens.name && !lens.rubric;

    try {
      const created = await createReview.mutateAsync({
        root: mode === 'baseline' ? rootFolder : headFolder,
        comparison,
        title: trimmedTitle !== '' ? trimmedTitle : null,
        lens: isDefaultLens ? undefined : lens,
      });
      onClose();
      navigate(reviewPath(created.id));
    } catch (error) {
      setSubmitError(errorMessage(error));
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <form onSubmit={(event) => void handleSubmit(event)} className="contents">
          <DialogHeader>
            <DialogTitle>Review a folder</DialogTitle>
            <DialogDescription>
              {mode === 'baseline'
                ? 'Snapshot a folder now and track revisions across rounds without Git.'
                : 'Compare two folders side by side to redline changes across every file.'}
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            <NavigationTabs<FolderMode>
              label="Folder review mode"
              appearance="segmented"
              value={mode}
              options={FOLDER_MODES}
              onValueChange={(next) => {
                setMode(next);
                setSubmitError(null);
              }}
            />

            {mode === 'baseline' ? (
              <FolderField
                label="Folder"
                path={rootFolder}
                onChange={setRootFolder}
                onPick={() => pickInto(setRootFolder)}
                picking={picking}
                disabled={busy}
              />
            ) : (
              <div className="space-y-3">
                <FolderField
                  label="Original folder (Base)"
                  path={baseFolder}
                  onChange={setBaseFolder}
                  onPick={() => pickInto(setBaseFolder)}
                  picking={picking}
                  disabled={busy}
                />
                <FolderField
                  label="Revised folder (Head)"
                  path={headFolder}
                  onChange={setHeadFolder}
                  onPick={() => pickInto(setHeadFolder)}
                  picking={picking}
                  disabled={busy}
                />
              </div>
            )}

            {identical && (
              <p role="alert" className="text-xs text-danger-fg">
                Choose two different folders to compare.
              </p>
            )}

            <div className="grid gap-3 sm:grid-cols-2">
              <div>
                <span className="mb-1.5 block text-xs font-medium text-text-secondary">Review lens</span>
                <LensPicker value={lens} onChange={setLens} align="start" className="w-full max-w-none justify-between" />
              </div>
              <Input
                label="Title (optional)"
                placeholder={defaultTitle}
                value={title}
                disabled={busy}
                onChange={(event) => setTitle(event.target.value)}
              />
            </div>

            {submitError && (
              <p role="alert" className="text-xs text-danger-fg">
                {submitError}
              </p>
            )}
          </div>

          <DialogFooter>
            <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" disabled={!ready || busy}>
              {busy ? 'Starting…' : 'Start review'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
