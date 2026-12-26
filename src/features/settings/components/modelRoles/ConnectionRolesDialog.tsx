/**
 * ConnectionRolesDialog
 *
 * The menu a connection row (llama.cpp, Ollama, a cloud model) opens from its
 * Configure button: what the connection serves, the role toggles it can take,
 * and the limits of what it serves. A downloaded model opens
 * LocalModelConfigModal instead, which also holds its load settings.
 */

import type { ReactNode } from 'react';

import { ChevronLeft } from 'lucide-react';

import { Button } from '@/components/ui';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';

interface ConnectionRolesDialogProps {
  title: string;
  /** Label over the served model, e.g. "Connected model". */
  servedLabel: string;
  served: string;
  /** A second line under the served model, such as the server URL. */
  detail?: string;
  /** The line under the toggles. */
  hint: string;
  onClose: () => void;
  /** The role toggles. */
  children: ReactNode;
  /** Under the roles: the limits of the model or models served. */
  limits?: ReactNode;
}

export function ConnectionRolesDialog({
  title,
  servedLabel,
  served,
  detail,
  hint,
  onClose,
  children,
  limits,
}: ConnectionRolesDialogProps) {
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        unstyled
        hideClose
        aria-describedby={undefined}
        overlayClassName="fixed inset-0 z-50 bg-overlay"
        className="fixed left-1/2 top-1/2 z-50 flex max-h-[85vh] w-[calc(100%-32px)] max-w-[520px] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden rounded-2xl border border-border-default bg-surface-overlay shadow-lg outline-hidden"
      >
        <div className="relative flex shrink-0 items-center justify-center border-b border-border-subtle px-12 py-3.5">
          <button
            type="button"
            onClick={onClose}
            aria-label="Close"
            className="absolute left-4 flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ChevronLeft className="h-4 w-4" />
          </button>
          <DialogTitle asChild>
            <h2 className="min-w-0 truncate text-sm font-semibold text-text-primary">{title}</h2>
          </DialogTitle>
        </div>

        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-6 py-5">
          <div>
            <div className="mb-1.5 text-xs font-medium text-text-secondary">{servedLabel}</div>
            <div className="flex flex-col gap-0.5 rounded-lg border border-border-subtle bg-surface px-3.5 py-2.5">
              <span className="truncate text-sm font-medium text-text-primary">{served}</span>
              {detail ? <span className="truncate font-mono text-xs text-text-muted">{detail}</span> : null}
            </div>
          </div>

          <div>
            <div className="mb-1.5 text-xs font-medium text-text-secondary">Roles</div>
            <div className="flex flex-wrap items-center gap-1.5">{children}</div>
            <p className="mt-1.5 text-xxs text-text-muted">{hint}</p>
          </div>

          {limits ? <div className="space-y-5 border-t border-border-subtle pt-4">{limits}</div> : null}
        </div>

        <div className="flex shrink-0 items-center justify-end gap-2 border-t border-border-subtle px-6 py-4">
          <Button type="button" onClick={onClose}>
            Done
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
