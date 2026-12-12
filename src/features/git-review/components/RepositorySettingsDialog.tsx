import { useMemo, useState } from 'react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Textarea } from '@/components/ui/textarea';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { RefSelect } from './RefSelect';
import { useRepository, useRepositorySettings, useSetRepositorySettings } from '../api/queries';
import { parseGlobs } from '../model/filter';

export interface RepositorySettingsDialogProps {
  root: string;
  repositoryName: string;
  onClose: () => void;
}

interface FormProps {
  settings: Wire.RepositorySettingsDto;
  /** The branch git itself points at, when there is one: what an empty choice falls back to. */
  detectedDefault: string | null;
  onClose: () => void;
}

function SettingsForm({ settings, detectedDefault, onClose }: FormProps) {
  const save = useSetRepositorySettings();
  const [defaultBase, setDefaultBase] = useState(settings.defaultBase ?? '');
  const [globs, setGlobs] = useState(settings.generatedGlobs.join('\n'));
  const unset = useMemo(
    () => ({
      label: detectedDefault ? `Detected: ${detectedDefault}` : 'Detected',
      description: 'What origin points at, else main, else master',
    }),
    [detectedDefault],
  );
  const next = parseGlobs(globs);
  const unchanged =
    defaultBase === (settings.defaultBase ?? '') &&
    next.length === settings.generatedGlobs.length &&
    next.every((glob, at) => glob === settings.generatedGlobs[at]);

  const submit = async () => {
    try {
      await save.mutateAsync({ ...settings, defaultBase: defaultBase === '' ? null : defaultBase, generatedGlobs: next });
      onClose();
    } catch (error) {
      toast.error("Couldn't save the repository's settings", { message: error instanceof Error ? error.message : String(error) });
    }
  };

  return (
    <>
      <RefSelect
        root={settings.root}
        label="Default base"
        value={defaultBase}
        onValueChange={setDefaultBase}
        unset={unset}
      />
      <Textarea
        label="Generated files"
        helperText="One pattern per line, written as in a .gitignore. Matching files count as generated, on top of lockfiles, minified files and vendored code."
        value={globs}
        rows={5}
        placeholder={'src/lib/bindings.ts\ncrates/**/.sqlx/**'}
        onChange={(event) => setGlobs(event.target.value)}
        className="font-mono text-xs"
      />
      <DialogFooter>
        <Button type="button" variant="outline" disabled={save.isPending} onClick={onClose}>
          Cancel
        </Button>
        <Button type="button" disabled={save.isPending || unchanged} onClick={() => void submit()}>
          {save.isPending ? 'Saving…' : 'Save'}
        </Button>
      </DialogFooter>
    </>
  );
}

/**
 * A repository's own settings: which branch reviews are compared against by
 * default, and which files count as generated. They belong to the
 * repository, so they apply to every review of it.
 */
export function RepositorySettingsDialog({ root, repositoryName, onClose }: RepositorySettingsDialogProps) {
  const settings = useRepositorySettings(root);
  const repository = useRepository(root);

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{repositoryName} settings</DialogTitle>
          <DialogDescription>Every review of this repository uses these.</DialogDescription>
        </DialogHeader>
        {settings.isError && (
          <p role="alert" className="text-xs text-danger-fg">
            The settings couldn&apos;t be loaded: {settings.error.message}
          </p>
        )}
        {settings.isPending && <p className="text-xs text-text-muted">Loading…</p>}
        {settings.data && (
          <SettingsForm settings={settings.data} detectedDefault={repository.data?.detectedDefaultBranch ?? null} onClose={onClose} />
        )}
      </DialogContent>
    </Dialog>
  );
}
