/**
 * Sidebar footer actions for exporting, importing, and resetting Settings.
 */

import { useState } from 'react';

import { Archive, RotateCcw, Upload } from 'lucide-react';

import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui';
import { describeFailure } from '@/lib/errorHandling';
import { useSettingsTransfer } from '@/shared/settings/useSettingsQuery';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { useJsonFileDialogs } from '../hooks/useJsonFileDialogs';

export function SettingsTransferActions() {
  const [showResetDialog, setShowResetDialog] = useState(false);
  const [isExporting, setIsExporting] = useState(false);
  const [isImporting, setIsImporting] = useState(false);
  const [isResetting, setIsResetting] = useState(false);

  const { resetSettings, exportSettings, importSettings } = useSettingsTransfer();
  const { saveJsonFile, openJsonFile } = useJsonFileDialogs();

  const handleReset = async () => {
    setIsResetting(true);
    const result = await resetSettings();
    setIsResetting(false);
    setShowResetDialog(false);

    if (result.ok) {
      toast.success('Settings reset to defaults', { duration: 3000 });
    } else {
      toast.error("Couldn't reset settings", { message: result.error, duration: 5000 });
    }
  };

  const handleExport = async () => {
    setIsExporting(true);
    try {
      const result = await exportSettings();
      if (!result.ok) {
        throw new Error(result.error);
      }

      const saved = await saveJsonFile('lattice-settings.json', result.data);
      if (!saved.ok) {
        toast.error("Couldn't export settings", {
          message: describeFailure(saved),
          duration: 5000,
        });
      } else if (saved.data) {
        toast.success('Settings exported successfully', { duration: 3000 });
      }
    } catch (error) {
      console.error("Couldn't export settings:", error);
      toast.error("Couldn't export settings", { message: String(error), duration: 5000 });
    } finally {
      setIsExporting(false);
    }
  };

  const handleImport = async () => {
    setIsImporting(true);
    try {
      const opened = await openJsonFile();
      if (!opened.ok) {
        toast.error("Couldn't import settings", {
          message: describeFailure(opened),
          duration: 5000,
        });
      } else if (opened.data !== null) {
        const result = await importSettings(opened.data);

        if (result.ok) {
          toast.success('Settings imported successfully', { duration: 3000 });
        } else {
          toast.error('Invalid settings file', { message: result.error, duration: 5000 });
        }
      }
    } catch (error) {
      console.error("Couldn't import settings:", error);
      toast.error("Couldn't import settings", { message: String(error), duration: 5000 });
    } finally {
      setIsImporting(false);
    }
  };

  return (
    <>
      <div className="shrink-0 space-y-0.5 border-t border-border-subtle p-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={handleAsyncEvent(handleExport)}
          disabled={isExporting}
          className="h-8 w-full justify-start gap-2.5 px-2.5 text-xs font-medium text-text-secondary hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary"
        >
          <Archive className="h-3.5 w-3.5 text-text-muted" aria-hidden="true" />
          {isExporting ? 'Exporting…' : 'Export settings'}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={handleAsyncEvent(handleImport)}
          disabled={isImporting}
          className="h-8 w-full justify-start gap-2.5 px-2.5 text-xs font-medium text-text-secondary hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary"
        >
          <Upload className="h-3.5 w-3.5 text-text-muted" aria-hidden="true" />
          {isImporting ? 'Importing…' : 'Import settings'}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => setShowResetDialog(true)}
          className="h-8 w-full justify-start gap-2.5 px-2.5 text-xs font-medium text-danger-fg hover:bg-danger-muted hover:text-danger-fg"
        >
          <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
          Reset settings
        </Button>
      </div>

      {/* Reset confirmation — Radix Dialog */}
      <Dialog open={showResetDialog} onOpenChange={setShowResetDialog}>
        <DialogContent
          hideClose
          className="max-w-sm"
          onInteractOutside={(event) => event.preventDefault()}
        >
          <DialogHeader>
            <DialogTitle className="text-base font-medium text-text-primary">
              Reset all settings?
            </DialogTitle>
            <DialogDescription className="text-sm text-text-secondary">
              Every setting goes back to its default. Export first if you want a copy.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="mt-5">
            <Button
              type="button"
              variant="outline"
              onClick={() => setShowResetDialog(false)}
            >
              Cancel
            </Button>
            <Button
              type="button"
              variant="destructive"
              onClick={() => {
                void handleReset();
              }}
              disabled={isResetting}
            >
              {isResetting ? 'Resetting…' : 'Reset'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
