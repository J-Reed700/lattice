import { useState } from 'react';

import { ArrowDownUp, BookmarkPlus, Check, ChevronDown, Pencil, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { PresetNameDialog, ReorderPresetsDialog } from './PresetDialogs';
import { useDeletePreset, usePresets, useReorderPresets, useSavePreset, type SavePresetArgs } from '../api/queries';
import { filterIsEmpty, filtersEqual, type Filter } from '../model/filter';

export interface PresetMenuProps {
  /** The repository under review: its own presets are listed with the ones for every repository. */
  root: string | null;
  /** The filter in force: which preset is marked, and whether there is one to save. */
  filter: Filter;
  /** A preset was picked: its filter becomes the one in force. */
  onApply: (preset: Wire.PresetDto) => void;
  /** A dialog was chosen: it is shown by `PresetMenuDialogs`, wherever the owner keeps it. */
  onOpen: (dialog: PresetDialog) => void;
}

/** The dialogs the menu opens. The owner keeps them apart from the menu, so they outlive whatever shows the menu. */
export type PresetDialog = { kind: 'save' } | { kind: 'rename'; preset: Wire.PresetDto } | { kind: 'reorder' };

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

const ROW_ACTION = 'text-text-muted hover:text-text-primary';

/** Named filters: apply one, and open the dialogs that save the one in force, rename, order and delete them. */
export function PresetMenu({ root, filter, onApply, onOpen }: PresetMenuProps) {
  const query = usePresets(root);
  const remove = useDeletePreset();
  const [menuOpen, setMenuOpen] = useState(false);
  const presets = query.data ?? [];

  const drop = async (preset: Wire.PresetDto) => {
    try {
      await remove.mutateAsync({ id: preset.id });
    } catch (error) {
      toast.error("Couldn't delete that preset", { message: message(error) });
    }
  };

  return (
    <Popover open={menuOpen} onOpenChange={setMenuOpen}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="border-border-subtle bg-transparent text-text-secondary shadow-none hover:border-border-default hover:bg-surface-raised hover:text-text-primary"
        >
          Presets
          <ChevronDown aria-hidden="true" />
        </Button>
      </PopoverTrigger>
      <PopoverContent align="start" aria-label="Filter presets" className="w-72 p-1.5">
        {query.isError && (
          <p role="alert" className="px-2.5 py-2 text-xs text-danger-fg">
            Presets couldn&apos;t be loaded: {query.error.message}
          </p>
        )}
        {!query.isError && presets.length === 0 && (
          <p className="px-2.5 py-2 text-xs text-text-muted">
            {query.isPending ? 'Loading…' : 'No presets yet. Save the filter in force to keep it.'}
          </p>
        )}
        <ul className="flex flex-col gap-px">
          {presets.map((preset) => (
            <li key={preset.id} className="flex items-center gap-0.5">
              <button
                type="button"
                onClick={() => {
                  onApply(preset);
                  setMenuOpen(false);
                }}
                className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-left text-ui text-text-primary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] focus-visible:bg-[hsl(var(--text-primary)/0.06)] focus-visible:outline-hidden"
              >
                <Check
                  aria-hidden="true"
                  className={cn('h-3.5 w-3.5 shrink-0 text-accent', !filtersEqual(preset.filter, filter) && 'invisible')}
                />
                <span className="min-w-0 flex-1 truncate">{preset.name}</span>
                {preset.root !== null && <span className="shrink-0 text-xs text-text-muted">This repository</span>}
              </button>
              <IconButton
                label={`Rename ${preset.name}`}
                className={ROW_ACTION}
                onClick={() => {
                  setMenuOpen(false);
                  onOpen({ kind: 'rename', preset });
                }}
              >
                <Pencil />
              </IconButton>
              <IconButton label={`Delete ${preset.name}`} className={ROW_ACTION} onClick={() => void drop(preset)}>
                <Trash2 />
              </IconButton>
            </li>
          ))}
        </ul>
        <div className="mt-1 flex flex-col gap-px border-t border-border-subtle pt-1">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={filterIsEmpty(filter)}
            className="justify-start"
            onClick={() => {
              setMenuOpen(false);
              onOpen({ kind: 'save' });
            }}
          >
            <BookmarkPlus aria-hidden="true" />
            Save as…
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={presets.length < 2}
            className="justify-start"
            onClick={() => {
              setMenuOpen(false);
              onOpen({ kind: 'reorder' });
            }}
          >
            <ArrowDownUp aria-hidden="true" />
            Order…
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}

export interface PresetMenuDialogsProps {
  root: string | null;
  repositoryName: string;
  /** The filter in force: what "Save as" keeps. */
  filter: Filter;
  /** The dialog the menu chose; `null` for none. */
  dialog: PresetDialog | null;
  onClose: () => void;
}

/**
 * The menu's dialogs. They are modal, and the toolbar that holds the menu can
 * fold away (hidden, and only peeking over the columns) while one is open, so
 * they are rendered by the toolbar itself, outside anything that folds.
 */
export function PresetMenuDialogs({ root, repositoryName, filter, dialog, onClose }: PresetMenuDialogsProps) {
  const presets = usePresets(root, dialog !== null).data ?? [];
  const save = useSavePreset();
  const reorder = useReorderPresets();

  const keep = async (title: string, preset: SavePresetArgs): Promise<boolean> => {
    try {
      await save.mutateAsync(preset);
      return true;
    } catch (error) {
      toast.error(title, { message: message(error) });
      return false;
    }
  };

  if (dialog === null) return null;
  switch (dialog.kind) {
    case 'save':
      return (
        <PresetNameDialog
          title="Save filter as a preset"
          description="Bring it back from the Presets menu in this review or any other."
          initialName=""
          takenNames={presets.map((preset) => preset.name)}
          repositoryName={root !== null ? repositoryName : undefined}
          submitLabel="Save"
          onCancel={onClose}
          onSubmit={(name, repositoryOnly) =>
            keep("Couldn't save the preset", { id: null, root: repositoryOnly ? root : null, name, filter })
          }
        />
      );
    case 'rename': {
      const { preset } = dialog;
      return (
        <PresetNameDialog
          title="Rename preset"
          description="Its filter and where it is available stay as they are."
          initialName={preset.name}
          takenNames={presets.filter((other) => other.id !== preset.id).map((other) => other.name)}
          submitLabel="Rename"
          onCancel={onClose}
          onSubmit={(name) =>
            keep("Couldn't rename the preset", { id: preset.id, root: preset.root, name, filter: preset.filter })
          }
        />
      );
    }
    case 'reorder':
      return (
        <ReorderPresetsDialog
          presets={presets}
          onClose={onClose}
          onReorder={async (ids) => {
            try {
              await reorder.mutateAsync({ root, ids });
            } catch (error) {
              toast.error("Couldn't change the order", { message: message(error) });
            }
          }}
        />
      );
  }
}
