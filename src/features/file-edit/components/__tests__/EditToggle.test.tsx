import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { EditToggle } from '../EditToggle';

describe('EditToggle', () => {
  it('offers to edit, and says it is on once it is', () => {
    const onToggle = vi.fn();
    const { rerender } = render(<EditToggle editing={false} onToggle={onToggle} />);
    const button = screen.getByRole('button', { name: 'Edit' });
    expect(button).toHaveAttribute('aria-pressed', 'false');
    expect(button.closest('span')).toHaveAttribute('title', expect.stringMatching(/^Edit this file \((⌘|Ctrl\+)E\)$/));

    fireEvent.click(button);
    expect(onToggle).toHaveBeenCalledTimes(1);

    rerender(<EditToggle editing onToggle={onToggle} />);
    expect(screen.getByRole('button', { name: 'Edit' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'Edit' }).closest('span')).toHaveAttribute('title', expect.stringMatching(/^Stop editing/));
  });

  it('is off, with the reason on hover and for a screen reader, when the file cannot be edited', () => {
    const onToggle = vi.fn();
    render(<EditToggle editing={false} onToggle={onToggle} disabledReason="Binary files can't be edited." />);
    const button = screen.getByRole('button', { name: 'Edit' });

    expect(button).toBeDisabled();
    expect(button.closest('span')).toHaveAttribute('title', "Binary files can't be edited.");
    expect(button).toHaveAttribute('aria-description', "Binary files can't be edited.");
    fireEvent.click(button);
    expect(onToggle).not.toHaveBeenCalled();
  });

  it('shows a dot while the file has unsaved changes, and not otherwise', () => {
    const { rerender } = render(<EditToggle editing onToggle={vi.fn()} />);
    expect(screen.queryByRole('img', { name: 'Unsaved changes' })).not.toBeInTheDocument();

    rerender(<EditToggle editing onToggle={vi.fn()} dirty />);
    expect(screen.getByRole('img', { name: 'Unsaved changes' })).toBeInTheDocument();
  });
});
