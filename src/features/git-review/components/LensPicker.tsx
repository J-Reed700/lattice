import { useState } from 'react';

import { Check, ChevronDown, Pencil, Plus, Sparkles } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { CustomLensDialog } from './CustomLensDialog';
import { useReviewLenses, useSetReviewLens } from '../api/lenses';
import { DEFAULT_REVIEW_LENS, type ReviewLensDto, type SavedReviewLensDto } from '../api/reviewTypes';
import { defaultLensLabel, LENS_PRESETS } from '../model/contentKind';

export interface LensPickerProps {
  /** Active lens value. */
  value: ReviewLensDto;
  /** When set, selecting a lens persists immediately for this review. */
  reviewId?: string;
  /** Controlled callback when picking a lens in a dialog before a review exists. */
  onChange?: (lens: ReviewLensDto) => void;
  size?: 'sm' | 'default';
  align?: 'start' | 'end';
  className?: string;
}

const errorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));

function isSavedSelected(value: ReviewLensDto, saved: SavedReviewLensDto): boolean {
  return (
    value.kind === saved.kind &&
    (value.name ?? '') === saved.name &&
    (value.rubric ?? '') === saved.rubric
  );
}

/**
 * Compact popover for choosing a built-in review lens (`Auto`, `General`,
 * `Editorial`, `Research`, `Contract`, `Code`) or a user-defined saved rubric.
 */
export function LensPicker({
  value,
  reviewId,
  onChange,
  size = 'sm',
  align = 'end',
  className,
}: LensPickerProps) {
  const [open, setOpen] = useState(false);
  const [dialogLens, setDialogLens] = useState<SavedReviewLensDto | 'new' | null>(null);
  const savedLenses = useReviewLenses(open);
  const setReviewLens = useSetReviewLens();

  const label = defaultLensLabel(value);
  const nonAuto = value.kind !== 'auto';
  const busy = setReviewLens.isPending;

  const applyLens = async (next: ReviewLensDto) => {
    setOpen(false);
    onChange?.(next);
    if (!reviewId) return;
    try {
      await setReviewLens.mutateAsync({ reviewId, lens: next });
    } catch (error) {
      toast.error("Couldn't change the review lens", { message: errorMessage(error) });
    }
  };

  return (
    <>
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            variant="outline"
            size={size}
            disabled={busy}
            aria-label={`Review lens: ${label}`}
            title="Choose how this review frames AI passes and feedback"
            className={cn(
              'max-w-[190px] gap-1.5',
              nonAuto && 'border-accent/40 bg-accent-muted/40 text-accent',
              className,
            )}
          >
            <Sparkles className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span className="truncate">{nonAuto ? label : 'Lens: Auto'}</span>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-text-muted" aria-hidden="true" />
          </Button>
        </PopoverTrigger>

        <PopoverContent align={align} aria-label="Review lenses" className="w-80 p-1.5">
          <div className="px-2 py-1.5">
            <p className="text-[11px] font-medium uppercase tracking-wider text-text-muted">Review lens</p>
          </div>

          <div role="listbox" aria-label="Built-in review lenses" className="space-y-0.5">
            {LENS_PRESETS.map((preset) => {
              const selected = value.kind === preset.kind && !value.name && !value.rubric;
              return (
                <button
                  key={preset.kind}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  onClick={() => void applyLens({ kind: preset.kind, name: null, rubric: null })}
                  className={cn(
                    'flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                    selected ? 'bg-accent-muted/50 text-text-primary' : 'hover:bg-surface-raised',
                  )}
                >
                  <span className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center text-accent">
                    {selected && <Check className="h-3.5 w-3.5" aria-hidden="true" />}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-ui font-medium text-text-primary">{preset.label}</span>
                    <span className="block text-xs leading-snug text-text-muted">{preset.description}</span>
                  </span>
                </button>
              );
            })}
          </div>

          {(savedLenses.data?.length ?? 0) > 0 && (
            <div className="mt-1.5 border-t border-border-subtle pt-1.5">
              <p className="px-2 py-1 text-[11px] font-medium uppercase tracking-wider text-text-muted">
                Saved rubrics
              </p>
              <div className="space-y-0.5">
                {savedLenses.data?.map((saved) => {
                  const selected = isSavedSelected(value, saved);
                  return (
                    <div
                      key={saved.id}
                      className={cn(
                        'group flex items-center gap-1 rounded-md pr-1 transition-colors duration-fast',
                        selected ? 'bg-accent-muted/50' : 'hover:bg-surface-raised',
                      )}
                    >
                      <button
                        type="button"
                        onClick={() =>
                          void applyLens({
                            kind: saved.kind,
                            name: saved.name,
                            rubric: saved.rubric.trim() === '' ? null : saved.rubric,
                          })
                        }
                        className="flex min-w-0 flex-1 items-start gap-2 rounded-md px-2 py-1.5 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <span className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center text-accent">
                          {selected && <Check className="h-3.5 w-3.5" aria-hidden="true" />}
                        </span>
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-ui font-medium text-text-primary">{saved.name}</span>
                          {saved.rubric && (
                            <span className="block truncate text-xs text-text-muted">{saved.rubric}</span>
                          )}
                        </span>
                      </button>
                      <button
                        type="button"
                        aria-label={`Edit ${saved.name}`}
                        title={`Edit ${saved.name}`}
                        onClick={() => {
                          setOpen(false);
                          setDialogLens(saved);
                        }}
                        className="flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-text-muted opacity-0 transition-opacity hover:bg-surface hover:text-text-primary focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring group-hover:opacity-100"
                      >
                        <Pencil className="h-3 w-3" aria-hidden="true" />
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div className="mt-1.5 border-t border-border-subtle pt-1.5">
            <button
              type="button"
              onClick={() => {
                setOpen(false);
                setDialogLens('new');
              }}
              className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-ui font-medium text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Plus className="h-3.5 w-3.5 text-accent" aria-hidden="true" />
              Create custom rubric…
            </button>
          </div>
        </PopoverContent>
      </Popover>

      {dialogLens !== null && (
        <CustomLensDialog
          lens={dialogLens === 'new' ? null : dialogLens}
          onClose={() => setDialogLens(null)}
          onSaved={(saved) => {
            void applyLens({
              kind: saved.kind,
              name: saved.name,
              rubric: saved.rubric.trim() === '' ? null : saved.rubric,
            });
          }}
          onDeleted={(deletedId) => {
            const removed = savedLenses.data?.find((entry) => entry.id === deletedId);
            if (removed && isSavedSelected(value, removed)) {
              void applyLens(DEFAULT_REVIEW_LENS);
            }
          }}
        />
      )}
    </>
  );
}
