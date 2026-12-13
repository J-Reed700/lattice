import { useRef, useState } from 'react';

import { Check, X } from 'lucide-react';

import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { IconButton } from './IconButton';

export interface InlineTitleEditorProps {
  /** Initial title text to edit. */
  value: string;
  /** Optional controlled draft value (preserves in-progress edits across virtualized unmounts). */
  draft?: string;
  /** Called whenever the draft input changes. */
  onDraftChange?: (nextDraft: string) => void;
  /** Accessible label for the text input (e.g. "Rename conversation: Foo"). */
  ariaLabel: string;
  /** Saves the trimmed non-empty title; returns true to close the editor. */
  onSave: (nextTitle: string) => Promise<boolean>;
  /** Closes the editor without saving. */
  onCancel: () => void;
  /** Toast message shown when the user tries to submit an empty title. */
  emptyMessage?: string;
  /** Accessible label for the Save button. */
  saveLabel?: string;
  /** Accessible label for the Cancel button. */
  cancelLabel?: string;
  className?: string;
  inputClassName?: string;
}

/**
 * Compact inline title editor shared by conversations and tangents across the
 * app. Handles Enter/Escape, empty-title validation, unchanged short-circuit,
 * and click isolation so parent rows or docks are not triggered while editing.
 */
export function InlineTitleEditor({
  value,
  draft,
  onDraftChange,
  ariaLabel,
  onSave,
  onCancel,
  emptyMessage = 'Title cannot be empty.',
  saveLabel = 'Save title',
  cancelLabel = 'Cancel rename',
  className,
  inputClassName,
}: InlineTitleEditorProps) {
  const [uncontrolledDraft, setUncontrolledDraft] = useState(value);
  const currentDraft = draft ?? uncontrolledDraft;
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);

  const updateDraft = (next: string) => {
    if (draft === undefined) {
      setUncontrolledDraft(next);
    }
    onDraftChange?.(next);
  };

  const commit = async () => {
    if (savingRef.current) return;
    const nextTitle = currentDraft.trim();
    if (!nextTitle) {
      toast.warning('Title required', {
        message: emptyMessage,
        duration: 2800,
      });
      return;
    }
    if (nextTitle === value.trim()) {
      onCancel();
      return;
    }
    savingRef.current = true;
    setSaving(true);
    try {
      const saved = await onSave(nextTitle);
      if (saved) onCancel();
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  return (
    <div
      className={cn('flex min-w-0 flex-1 items-center gap-1', className)}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      <input
        autoFocus
        value={currentDraft}
        disabled={saving}
        onChange={(e) => updateDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            e.stopPropagation();
            void commit();
            return;
          }
          if (e.key === 'Escape') {
            e.preventDefault();
            e.stopPropagation();
            onCancel();
          }
        }}
        className={cn(
          'h-6 min-w-0 flex-1 rounded-sm border border-border-default bg-bg px-2 text-sm text-text-primary outline-hidden transition-colors duration-fast focus:border-accent disabled:opacity-60',
          inputClassName,
        )}
        aria-label={ariaLabel}
      />
      <IconButton
        label={saveLabel}
        disabled={saving}
        onClick={handleAsyncEvent(async (e) => {
          e.stopPropagation();
          await commit();
        })}
      >
        <Check />
      </IconButton>
      <IconButton
        label={cancelLabel}
        disabled={saving}
        onClick={(e) => {
          e.stopPropagation();
          onCancel();
        }}
      >
        <X />
      </IconButton>
    </div>
  );
}
