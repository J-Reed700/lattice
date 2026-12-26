import { useState } from 'react';

import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';

import { ConnectionRolesDialog } from './ConnectionRolesDialog';

describe('ConnectionRolesDialog', () => {
  it('restores focus to its opener button when closed', async () => {
    const user = userEvent.setup();

    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <div>
          <button type="button" onClick={() => setOpen(true)}>
            Configure connection
          </button>
          {open && (
            <ConnectionRolesDialog
              title="Ollama"
              servedLabel="Connected model"
              served="llama3.2"
              detail="http://127.0.0.1:11434"
              hint="Choose roles for this server."
              onClose={() => setOpen(false)}
            >
              <button type="button">Chat</button>
            </ConnectionRolesDialog>
          )}
        </div>
      );
    }

    render(<Harness />);
    const opener = screen.getByRole('button', { name: 'Configure connection' });
    opener.focus();
    await user.click(opener);

    expect(screen.getByRole('dialog')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Ollama' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Done' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(document.activeElement).toBe(opener);
  });
});
