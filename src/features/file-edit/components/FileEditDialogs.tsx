import { ConflictDialog } from './ConflictDialog';
import { UnsavedDialog } from './UnsavedDialog';
import { useDialogStore } from '../stores/dialogStore';

/**
 * The questions the editor asks: a file that changed on disk under an edit, and
 * work that is about to be lost. Mount it once at the app root; anything that
 * asks (a save, a guard) settles when the person chooses here.
 */
export function FileEditDialogs() {
  const requests = useDialogStore((state) => state.requests);
  const close = useDialogStore((state) => state.close);
  // The newest question is the one shown; an older one waits behind it.
  const newest = requests[requests.length - 1]?.id;

  return (
    <>
      {requests.map((request) =>
        request.kind === 'conflict' ? (
          <ConflictDialog
            key={request.id}
            request={request}
            open={request.id === newest}
            onChoose={(choice) => {
              request.resolve(choice);
              close(request.id);
            }}
          />
        ) : (
          <UnsavedDialog
            key={request.id}
            request={request}
            open={request.id === newest}
            onChoose={(proceed) => {
              request.resolve(proceed);
              close(request.id);
            }}
          />
        ),
      )}
    </>
  );
}
