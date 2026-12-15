import { useState, type FormEvent } from 'react';

import { FileUp, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Textarea } from '@/components/ui/textarea';
import { toast } from '@/stores/toastStore';

import { useDeleteReviewLens, useSaveReviewLens } from '../api/lenses';
import { useFilePickers } from '../hooks/useFilePickers';

import type { ReviewLensKindDto, SavedReviewLensDto } from '../api/reviewTypes';

type EditableLensKind = Exclude<ReviewLensKindDto, 'auto'>;

const LENS_KINDS: ReadonlyArray<{ value: EditableLensKind; label: string }> = [
  { value: 'custom', label: 'Custom rubric' },
  { value: 'editorial', label: 'Editorial' },
  { value: 'research', label: 'Research' },
  { value: 'contract', label: 'Contract' },
  { value: 'general', label: 'General' },
  { value: 'code', label: 'Code' },
];

export interface CustomLensDialogProps {
  /** Existing saved lens to edit; `null` creates a new saved lens. */
  lens: SavedReviewLensDto | null;
  onClose: () => void;
  onSaved: (saved: SavedReviewLensDto) => void;
  onDeleted?: (id: string) => void;
}

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/**
 * Modal dialog for creating, editing, or deleting a reusable custom review
 * lens / rubric. Supports typing criteria directly or loading them from a text
 * or Markdown file on disk.
 */
export function CustomLensDialog({ lens, onClose, onSaved, onDeleted }: CustomLensDialogProps) {
  const initialKind: EditableLensKind = lens?.kind && lens.kind !== 'auto' ? lens.kind : 'custom';
  const [name, setName] = useState(lens?.name ?? '');
  const [kind, setKind] = useState<EditableLensKind>(initialKind);
  const [rubric, setRubric] = useState(lens?.rubric ?? '');
  const saveLens = useSaveReviewLens();
  const deleteLens = useDeleteReviewLens();
  const { readRubricFile, picking } = useFilePickers();

  const trimmedName = name.trim();
  const trimmedRubric = rubric.trim();
  const busy = saveLens.isPending || deleteLens.isPending || picking;
  const needsRubric = kind === 'custom' && trimmedRubric === '';
  const canSubmit = !busy && trimmedName !== '' && !needsRubric;

  const handleLoadFromFile = async () => {
    const content = await readRubricFile();
    if (content !== null) setRubric(content);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (!canSubmit) return;
    try {
      const saved = await saveLens.mutateAsync({
        id: lens?.id ?? null,
        name: trimmedName,
        kind,
        rubric: trimmedRubric,
        position: lens?.position ?? null,
      });
      onSaved(saved);
      onClose();
    } catch (error) {
      toast.error("Couldn't save the review lens", { message: errorMessage(error) });
    }
  };

  const handleDelete = async () => {
    if (!lens || busy) return;
    try {
      await deleteLens.mutateAsync(lens.id);
      onDeleted?.(lens.id);
      onClose();
    } catch (error) {
      toast.error("Couldn't delete the review lens", { message: errorMessage(error) });
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <form onSubmit={(event) => void handleSubmit(event)} className="contents">
          <DialogHeader>
            <DialogTitle>{lens ? 'Edit review rubric' : 'Create custom rubric'}</DialogTitle>
            <DialogDescription>
              Define the criteria Lattice uses when reviewing with AI and framing feedback.
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4">
            <Input
              label="Name"
              placeholder="e.g. Board Memo, Grant Peer Review, Vendor MSA"
              value={name}
              disabled={busy}
              onChange={(event) => setName(event.target.value)}
            />

            <div>
              <label htmlFor="custom-lens-kind" className="mb-1.5 block text-xs font-medium text-text-secondary">
                Base lens
              </label>
              <Select
                value={kind}
                disabled={busy}
                onValueChange={(value) => {
                  const found = LENS_KINDS.find((entry) => entry.value === value);
                  if (found) setKind(found.value);
                }}
              >
                <SelectTrigger id="custom-lens-kind" aria-label="Base lens" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {LENS_KINDS.map((entry) => (
                    <SelectItem key={entry.value} value={entry.value}>
                      {entry.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <div>
              <div className="mb-1.5 flex items-center justify-between gap-2">
                <label htmlFor="custom-lens-rubric" className="text-xs font-medium text-text-secondary">
                  Rubric criteria{kind === 'custom' ? '' : ' (optional)'}
                </label>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => void handleLoadFromFile()}
                  className="h-6 px-2 text-xs text-text-secondary"
                >
                  <FileUp className="h-3.5 w-3.5" aria-hidden="true" />
                  {picking ? 'Loading…' : 'Load from file…'}
                </Button>
              </div>
              <Textarea
                id="custom-lens-rubric"
                rows={6}
                disabled={busy}
                placeholder="List what matters most: structure, evidence, obligations, risks, style rules, or domain checks…"
                value={rubric}
                onChange={(event) => setRubric(event.target.value)}
              />
            </div>
          </div>

          <DialogFooter className="sm:justify-between">
            <div>
              {lens && (
                <Button
                  type="button"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => void handleDelete()}
                  className="text-danger-fg hover:bg-danger-muted/50 hover:text-danger-fg"
                >
                  <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                  {deleteLens.isPending ? 'Deleting…' : 'Delete'}
                </Button>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
                Cancel
              </Button>
              <Button type="submit" disabled={!canSubmit}>
                {saveLens.isPending ? 'Saving…' : lens ? 'Save rubric' : 'Create rubric'}
              </Button>
            </div>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
