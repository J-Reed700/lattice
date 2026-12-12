import { useId, useState, type FormEvent } from 'react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { SortableList } from '@/components/ui/SortableList';
import type * as Wire from '@/lib/bindings';

const MAX_NAME_LENGTH = 80;

export interface PresetNameDialogProps {
  title: string;
  description: string;
  initialName: string;
  /** Names already taken in the list: a new preset takes another, so the list reads unambiguously. */
  takenNames: readonly string[];
  /** Offered when saving a new preset: keep it to this repository. */
  repositoryName?: string;
  submitLabel: string;
  /** Resolves `true` once saved; the dialog stays open on `false`. */
  onSubmit: (name: string, repositoryOnly: boolean) => Promise<boolean>;
  onCancel: () => void;
}

/** Names a preset, for saving or renaming. The name must be new to the list. */
export function PresetNameDialog({
  title,
  description,
  initialName,
  takenNames,
  repositoryName,
  submitLabel,
  onSubmit,
  onCancel,
}: PresetNameDialogProps) {
  const [name, setName] = useState(initialName);
  const [repositoryOnly, setRepositoryOnly] = useState(false);
  const [saving, setSaving] = useState(false);
  const trimmed = name.trim();
  const taken = takenNames.some((other) => other.toLowerCase() === trimmed.toLowerCase());

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (trimmed === '' || taken) return;
    setSaving(true);
    try {
      if (await onSubmit(trimmed, repositoryOnly)) onCancel();
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !saving && onCancel()}>
      <DialogContent className="sm:max-w-md">
        <form onSubmit={(event) => void submit(event)} className="contents">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>{description}</DialogDescription>
          </DialogHeader>
          <Input
            label="Name"
            value={name}
            maxLength={MAX_NAME_LENGTH}
            disabled={saving}
            error={taken ? 'A preset with that name already exists.' : undefined}
            onChange={(event) => setName(event.target.value)}
          />
          {repositoryName !== undefined && (
            <Checkbox
              label={`Only for ${repositoryName}`}
              description="Otherwise it is there in every repository."
              checked={repositoryOnly}
              disabled={saving}
              onCheckedChange={setRepositoryOnly}
            />
          )}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={saving} onClick={onCancel}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving || trimmed === '' || taken}>
              {saving ? 'Saving…' : submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export interface ReorderPresetsDialogProps {
  presets: readonly Wire.PresetDto[];
  onReorder: (ids: string[]) => Promise<void>;
  onClose: () => void;
}

/**
 * A name for each preset that no other has, so a list can be ordered by what
 * it shows: a second "Quiet" is "Quiet (2)". The saving dialog refuses a
 * repeated name, but a list that holds one (made elsewhere, or by an earlier
 * build) must still be orderable.
 */
function distinctLabels(presets: readonly Wire.PresetDto[]): string[] {
  const taken = new Set<string>();
  return presets.map(({ name }) => {
    let label = name;
    for (let count = 2; taken.has(label); count += 1) label = `${name} (${count})`;
    taken.add(label);
    return label;
  });
}

/** The presets in the order the menu lists them; each move is saved as it is made. */
export function ReorderPresetsDialog({ presets, onReorder, onClose }: ReorderPresetsDialogProps) {
  const labelId = useId();
  const labels = distinctLabels(presets);
  const idOf = new Map(labels.map((label, at) => [label, presets[at].id]));
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Order presets</DialogTitle>
          <DialogDescription>The menu lists them in this order.</DialogDescription>
        </DialogHeader>
        <span id={labelId} className="sr-only">
          Presets, in the order the menu lists them
        </span>
        <SortableList
          values={labels}
          labelledBy={labelId}
          onReorder={(ordered) => {
            void onReorder(ordered.flatMap((label) => idOf.get(label) ?? []));
          }}
        />
        <DialogFooter>
          <Button type="button" onClick={onClose}>
            Done
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
