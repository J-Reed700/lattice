import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';

import { ZoomControls } from '../ZoomControls';

function controls(over: Partial<Parameters<typeof ZoomControls>[0]> = {}) {
  const onZoom = vi.fn();
  const onCodeSize = vi.fn();
  render(
    <TooltipProvider delayDuration={0}>
      <ZoomControls zoom="strip" onZoom={onZoom} codePx={12.5} onCodeSize={onCodeSize} {...over} />
    </TooltipProvider>,
  );
  return { onZoom, onCodeSize, user: userEvent.setup() };
}

describe('the zoom control', () => {
  it('shows the three levels, with the one the reader is at pressed', () => {
    controls({ zoom: 'focus' });
    const group = screen.getByRole('group', { name: 'Zoom' });
    expect(group).toHaveAttribute('title', expect.stringContaining('⌘='));
    expect(screen.getByRole('button', { name: 'Map' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('button', { name: 'Strip' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('button', { name: 'Focus' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('goes to the level that was pressed', async () => {
    const { onZoom, user } = controls();
    await user.click(screen.getByRole('button', { name: 'Map' }));
    await user.click(screen.getByRole('button', { name: 'Focus' }));
    expect(onZoom.mock.calls).toEqual([['map'], ['focus']]);
  });
});

describe('the code size control', () => {
  it('shows the size, and steps it larger, smaller and back to the usual', async () => {
    const { onCodeSize, user } = controls({ codePx: 14 });
    const reset = screen.getByRole('button', { name: 'Code size 14 px. Reset' });
    expect(reset).toHaveTextContent('14 px');
    await user.click(screen.getByRole('button', { name: 'Larger code' }));
    await user.click(screen.getByRole('button', { name: 'Smaller code' }));
    await user.click(reset);
    expect(onCodeSize.mock.calls).toEqual([[1], [-1], [0]]);
  });
});
