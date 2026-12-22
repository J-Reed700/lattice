import { useState } from 'react';

import { format } from 'date-fns';

import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Textarea,
} from '@/components/ui';
import { DatePicker } from '@/components/ui/DatePicker';
import { useMemoryMutations } from '@/features/memory/api/queries';
import {
  dayToTimestamp,
  normalizeSensitivity,
  SENSITIVITY_META,
  WRITABLE_MEMORY_KINDS,
} from '@/features/memory/model/formatters';
import { SensitivityBadge } from '@/features/memory/shared/SensitivityBadge';
import type { MemoryCatalogItemDto, MemorySpaceCountDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

function parseLocalDate(iso: string): Date | undefined {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso);
  if (!m) return undefined;
  return new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
}

function formatDateInput(date: Date | undefined): string {
  return date ? format(date, 'yyyy-MM-dd') : '';
}

interface MemoryComposerFormProps {
  onClose: () => void;
  onSaved?: (itemId: string) => void;
  spaces: MemorySpaceCountDto[];
  defaultSpaceId?: string | null;
  editingItem?: MemoryCatalogItemDto | null;
}

interface MemoryComposerDialogProps extends MemoryComposerFormProps {
  isOpen: boolean;
}

export function MemoryComposerDialog({ isOpen, ...form }: MemoryComposerDialogProps) {
  return (
    <Dialog open={isOpen} onOpenChange={(open) => !open && form.onClose()}>
      <DialogContent className="max-w-lg">
        <DialogTitle>{form.editingItem ? 'Correct memory' : 'Remember something new'}</DialogTitle>
        <DialogDescription>
          {form.editingItem
            ? 'Replaces this memory. The earlier wording stays in its history.'
            : 'Lattice uses this in the chats you share it with.'}
        </DialogDescription>
        <MemoryComposerForm key={form.editingItem?.id ?? 'new'} {...form} />
      </DialogContent>
    </Dialog>
  );
}

/** Mounted once per opening, so a background refresh never resets what is typed. */
function MemoryComposerForm({
  onClose,
  onSaved,
  spaces,
  defaultSpaceId = null,
  editingItem = null,
}: MemoryComposerFormProps) {
  const { create, applyCommand } = useMemoryMutations();
  const [text, setText] = useState(editingItem?.label ?? '');
  const [kind, setKind] = useState('user_fact');
  const [scope, setScope] = useState<'personal' | 'space'>(defaultSpaceId ? 'space' : 'personal');
  const [chosenSpaceId, setChosenSpaceId] = useState(defaultSpaceId);
  const [validFrom, setValidFrom] = useState(editingItem?.validFrom?.slice(0, 10) ?? '');
  const [validUntil, setValidUntil] = useState(editingItem?.validUntil?.slice(0, 10) ?? '');

  const spaceId = chosenSpaceId ?? spaces[0]?.spaceId ?? '';
  const selectedSpace = spaces.find((s) => s.spaceId === spaceId);
  const isPending = create.isPending || applyCommand.isPending;

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = text.trim();
    if (!trimmed || isPending) return;
    const dates = {
      validFrom: dayToTimestamp(validFrom, editingItem?.validFrom),
      validUntil: dayToTimestamp(validUntil, editingItem?.validUntil),
    };

    try {
      const saved = editingItem
        ? await applyCommand.mutateAsync({
            action: 'correct',
            memoryId: editingItem.id,
            text: trimmed,
            scope: null,
            spaceId: null,
            ...dates,
          })
        : await create.mutateAsync({
            text: trimmed,
            kind,
            scope,
            spaceId: scope === 'space' ? spaceId || null : null,
            ...dates,
          });
      toast.success(editingItem ? 'Memory corrected' : 'Memory saved');
      onSaved?.(saved.itemId);
      onClose();
    } catch (error) {
      toast.error(editingItem ? 'Could not correct memory' : 'Could not save memory', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <form onSubmit={(e) => void handleSubmit(e)} className="mt-3 space-y-4">
      <div>
        <label htmlFor="memory-composer-text" className="mb-1.5 block text-xs font-medium text-text-secondary">
          Statement
        </label>
        <Textarea
          id="memory-composer-text"
          rows={3}
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder="e.g., I prefer short answers with an example"
          autoFocus
        />
      </div>

      {!editingItem && (
        <div className="grid grid-cols-2 gap-3">
          <div>
            <span className="mb-1.5 block text-xs font-medium text-text-secondary">Kind</span>
            <Select value={kind} onValueChange={setKind}>
              <SelectTrigger aria-label="Memory kind">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {WRITABLE_MEMORY_KINDS.map((k) => (
                  <SelectItem key={k.value} value={k.value}>
                    {k.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>

          <div>
            <span className="mb-1.5 block text-xs font-medium text-text-secondary">Scope</span>
            <Select
              value={scope}
              onValueChange={(v) => setScope(v === 'space' ? 'space' : 'personal')}
            >
              <SelectTrigger aria-label="Memory scope">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="personal">Personal (all chats)</SelectItem>
                <SelectItem value="space">Specific space</SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>
      )}

      {!editingItem && scope === 'space' && (
        <div>
          <div className="mb-1.5 flex items-center justify-between">
            <span className="text-xs font-medium text-text-secondary">Space</span>
            {selectedSpace && <SensitivityBadge sensitivity={selectedSpace.sensitivity} />}
          </div>
          <Select value={spaceId} onValueChange={setChosenSpaceId}>
            <SelectTrigger aria-label="Target space">
              <SelectValue placeholder="Choose a space" />
            </SelectTrigger>
            <SelectContent>
              {spaces.map((sp) => (
                <SelectItem key={sp.spaceId} value={sp.spaceId}>
                  {sp.spaceName}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {selectedSpace && (
            <p className="mt-1 text-xxs text-text-muted">
              {SENSITIVITY_META[normalizeSensitivity(selectedSpace.sensitivity)].description}
            </p>
          )}
        </div>
      )}

      <div className="grid grid-cols-2 gap-3">
        <div>
          <span className="mb-1.5 block text-xs font-medium text-text-secondary">
            Valid from <span className="font-normal text-text-muted">(optional)</span>
          </span>
          <DatePicker
            selected={parseLocalDate(validFrom)}
            onSelect={(d) => setValidFrom(formatDateInput(d))}
            placeholder="Start date"
            className="w-full"
          />
        </div>
        <div>
          <span className="mb-1.5 block text-xs font-medium text-text-secondary">
            Valid until <span className="font-normal text-text-muted">(optional)</span>
          </span>
          <DatePicker
            selected={parseLocalDate(validUntil)}
            onSelect={(d) => setValidUntil(formatDateInput(d))}
            placeholder="End date"
            className="w-full"
          />
        </div>
      </div>

      <div className="flex justify-end gap-2 pt-2">
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          Cancel
        </Button>
        <Button
          type="submit"
          size="sm"
          disabled={!text.trim() || (!editingItem && scope === 'space' && !spaceId) || isPending}
        >
          {editingItem ? 'Save correction' : 'Remember'}
        </Button>
      </div>
    </form>
  );
}
