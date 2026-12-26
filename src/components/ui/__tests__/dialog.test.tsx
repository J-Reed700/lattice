import { useState } from 'react';

import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ToastContainer } from '@/components/Toast/ToastContainer';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { useToastStore } from '@/stores/toastStore';

function Harness({ hideClose = false, unstyled = false }: { hideClose?: boolean; unstyled?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>Open settings</button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent hideClose={hideClose} unstyled={unstyled} aria-describedby={undefined} className="custom-surface">
          <DialogTitle asChild><h3 className="own-title">Reset everything?</h3></DialogTitle>
          <button type="button" onClick={() => setOpen(false)}>Keep</button>
        </DialogContent>
      </Dialog>
    </>
  );
}

describe('the dialog primitive', () => {
  it('returns focus to what opened it when no trigger is wired', async () => {
    const user = userEvent.setup();
    render(<Harness />);
    const opener = screen.getByRole('button', { name: 'Open settings' });

    await user.click(opener);
    expect(screen.getByRole('dialog', { name: 'Reset everything?' })).toBeVisible();
    await user.keyboard('{Escape}');

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await waitFor(() => expect(opener).toHaveFocus());
  });

  it('draws its close button unless the dialog has its own way out', async () => {
    const user = userEvent.setup();
    const { unmount } = render(<Harness />);
    await user.click(screen.getByRole('button', { name: 'Open settings' }));
    expect(screen.getByRole('button', { name: 'Close' })).toBeInTheDocument();
    unmount();

    render(<Harness hideClose />);
    await user.click(screen.getByRole('button', { name: 'Open settings' }));
    expect(screen.queryByRole('button', { name: 'Close' })).not.toBeInTheDocument();
  });

  it('keeps a title passed as its own element styled as it is', async () => {
    const user = userEvent.setup();
    render(<Harness />);
    await user.click(screen.getByRole('button', { name: 'Open settings' }));

    expect(screen.getByRole('heading', { name: 'Reset everything?' })).toHaveAttribute('class', 'own-title');
  });

  it('applies only the caller\'s classes to an unstyled surface', async () => {
    const user = userEvent.setup();
    render(<Harness unstyled />);
    await user.click(screen.getByRole('button', { name: 'Open settings' }));

    expect(screen.getByRole('dialog')).toHaveAttribute('class', 'custom-surface');
  });

  it('merges onto the caller\'s own element with asChild', async () => {
    render(
      <Dialog open>
        <DialogContent asChild unstyled hideClose aria-describedby={undefined}>
          <aside className="own-panel">
            <DialogTitle>Spaces</DialogTitle>
          </aside>
        </DialogContent>
      </Dialog>,
    );

    const panel = screen.getByRole('dialog', { name: 'Spaces' });
    expect(panel.tagName).toBe('ASIDE');
    expect(panel).toHaveClass('own-panel');
  });
});

describe('a toast while a dialog is open', () => {
  beforeEach(() => useToastStore.getState().dismissAll());

  function Form({ modal = true, onInteractOutside }: {
    modal?: boolean;
    onInteractOutside?: React.ComponentProps<typeof DialogContent>['onInteractOutside'];
  }) {
    const [open, setOpen] = useState(true);
    return (
      <>
        <Dialog open={open} onOpenChange={setOpen} modal={modal}>
          <DialogContent aria-describedby={undefined} onInteractOutside={onInteractOutside}>
            <DialogTitle>Rename</DialogTitle>
            <input aria-label="Name" />
          </DialogContent>
        </Dialog>
        <ToastContainer />
      </>
    );
  }

  const showToast = async () => {
    act(() => {
      useToastStore.getState().addToast({ type: 'error', title: 'Could not save', duration: 0 });
    });
    // Radix starts listening for outside clicks a tick after a dialog opens.
    await act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
  };
  // By label: a modal dialog opened before the toast hides it from queries by role.
  const dismissButton = () => screen.getByLabelText('Dismiss notification');

  it('leaves the dialog open when the toast is dismissed', async () => {
    const user = userEvent.setup();
    render(<Form />);
    await showToast();

    await user.click(dismissButton());

    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(0));
    expect(screen.getByRole('dialog', { name: 'Rename' })).toBeInTheDocument();
  });

  it('leaves a dialog that is not modal open when focus moves into the toast', async () => {
    render(<Form modal={false} />);
    await showToast();

    act(() => dismissButton().focus());

    expect(screen.getByRole('dialog', { name: 'Rename' })).toBeInTheDocument();
  });

  it('still tells the caller, and still closes on a click anywhere else', async () => {
    const onInteractOutside = vi.fn();
    render(<Form onInteractOutside={onInteractOutside} />);
    await showToast();

    fireEvent.pointerDown(dismissButton());
    expect(onInteractOutside).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('dialog', { name: 'Rename' })).toBeInTheDocument();

    fireEvent.pointerDown(document.body);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });
});
