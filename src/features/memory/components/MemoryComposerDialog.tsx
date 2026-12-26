import { useEffect, useRef, useState } from 'react';

import { useDiscardGuard } from '@/components/ConfirmDialog';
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
import type { MemoryCatalogItemDto, MemorySpaceCountDto } from '@/lib/bindings';
import {
  normalizeSensitivity,
  SENSITIVITY_META,
  WRITABLE_MEMORY_KINDS,
} from '@/shared/memory/formatters';
import { SensitivityBadge } from '@/shared/memory/SensitivityBadge';
import { toast } from '@/stores/toastStore';
import {
  dateToDay,
  dayToDate,
  localDayOf,
  validityRangeInstants,
} from '@/utils/validityDates';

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
  const [dirty, setDirty] = useState(false);
  const discard = useDiscardGuard({ open: isOpen, dirty, onClose: form.onClose });
  return (
    <>
      <Dialog open={isOpen} onOpenChange={discard.onOpenChange}>
        <DialogContent className="max-w-lg" onInteractOutside={discard.onInteractOutside}>
          <DialogTitle>{form.editingItem ? 'Correct memory' : 'Remember something new'}</DialogTitle>
          <DialogDescription>
            {form.editingItem
              ? 'Replaces this memory. The earlier wording stays in its history.'
              : 'Lattice uses this in the chats you share it with.'}
          </DialogDescription>
          <MemoryComposerForm
            key={form.editingItem?.id ?? 'new'}
            {...form}
            onDirtyChange={setDirty}
          />
        </DialogContent>
      </Dialog>
      {discard.confirmDialog}
    </>
  );
}

/** Mounted once per opening, so a background refresh never resets what is typed. */
function MemoryComposerForm({
  onClose,
  onSaved,
  spaces,
  defaultSpaceId = null,
  editingItem = null,
  onDirtyChange,
}: MemoryComposerFormProps & { onDirtyChange: (dirty: boolean) => void }) {
  const { create, applyCommand } = useMemoryMutations();
  // What the form opened with, which a background refresh does not move.
  const [initial] = useState(() => ({
    text: editingItem?.label ?? '',
    kind: 'user_fact',
    scope: defaultSpaceId ? ('space' as const) : ('personal' as const),
    spaceId: defaultSpaceId,
    validFrom: localDayOf(editingItem?.validFrom),
    validUntil: localDayOf(editingItem?.validUntil),
  }));
  const [text, setText] = useState(initial.text);
  const [kind, setKind] = useState(initial.kind);
  const [scope, setScope] = useState<'personal' | 'space'>(initial.scope);
  const [chosenSpaceId, setChosenSpaceId] = useState(initial.spaceId);
  const [validFrom, setValidFrom] = useState(initial.validFrom);
  const [validUntil, setValidUntil] = useState(initial.validUntil);
  const dirty =
    text !== initial.text ||
    kind !== initial.kind ||
    scope !== initial.scope ||
    // With none chosen, the list shows the first space.
    (chosenSpaceId ?? spaces[0]?.spaceId) !== (initial.spaceId ?? spaces[0]?.spaceId) ||
    validFrom !== initial.validFrom ||
    validUntil !== initial.validUntil;
  useEffect(() => {
    onDirtyChange(dirty);
    return () => onDirtyChange(false);
  }, [dirty, onDirtyChange]);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const spaceId = chosenSpaceId ?? spaces[0]?.spaceId ?? '';
  const selectedSpace = spaces.find((s) => s.spaceId === spaceId);
  const isPending = create.isPending || applyCommand.isPending;
  // `yyyy-MM-dd` days sort as text. The calendar stops this being picked for the
  // end date, but the start date can still be moved past it.
  const endsBeforeStart = validFrom !== '' && validUntil !== '' && validUntil < validFrom;

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    const trimmed = text.trim();
    if (!trimmed || isPending || endsBeforeStart) return;
    const dates = validityRangeInstants(
      validFrom,
      validUntil,
      editingItem?.validFrom,
      editingItem?.validUntil,
    );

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
      // Closed while saving: whatever is open now is not this form's to close.
      if (!mounted.current) return;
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
            aria-label="Valid from"
            selected={dayToDate(validFrom)}
            onSelect={(d) => setValidFrom(dateToDay(d))}
            placeholder="Start date"
            className="w-full"
          />
        </div>
        <div>
          <span className="mb-1.5 block text-xs font-medium text-text-secondary">
            Valid until <span className="font-normal text-text-muted">(optional)</span>
          </span>
          <DatePicker
            aria-label="Valid until"
            selected={dayToDate(validUntil)}
            onSelect={(d) => setValidUntil(dateToDay(d))}
            minDate={dayToDate(validFrom) ?? new Date()}
            placeholder="End date"
            className="w-full"
          />
          <p className="mt-1 text-xxs text-text-muted">Used through the end of that day.</p>
        </div>
      </div>

      {endsBeforeStart && (
        <p role="alert" className="text-xs text-danger-fg">
          “Valid until” is before “Valid from”.
        </p>
      )}

      <div className="flex justify-end gap-2 pt-2">
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          Cancel
        </Button>
        <Button
          type="submit"
          size="sm"
          disabled={
            !text.trim() ||
            (!editingItem && scope === 'space' && !spaceId) ||
            endsBeforeStart ||
            isPending
          }
        >
          {editingItem ? 'Save correction' : 'Remember'}
        </Button>
      </div>
    </form>
  );
}
