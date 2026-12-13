import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog';

import { ForgeHostsSettings } from './ForgeHostsSettings';

/**
 * The code hosts, in a dialog: where the page sends someone who needs a host
 * or a token before a change request can be opened (design §11.8). The same
 * list lives in Settings.
 */
export function ForgeHostsDialog({ onClose }: { onClose: () => void }) {
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>Code hosts</DialogTitle>
          <DialogDescription>Where Lattice reads change requests from, and publishes your comments to when you choose.</DialogDescription>
        </DialogHeader>
        <ForgeHostsSettings inDialog />
      </DialogContent>
    </Dialog>
  );
}
