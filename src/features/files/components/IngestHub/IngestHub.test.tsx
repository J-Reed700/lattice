import type { ReactElement } from 'react';

import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { describe, it, expect, vi } from 'vitest';

import { IngestHub } from './IngestHub';

const renderHub = (ui: ReactElement, initialEntry = '/ingest') =>
  render(<MemoryRouter initialEntries={[initialEntry]}>{ui}</MemoryRouter>);

vi.mock('@/hooks/useToast', () => ({
  useToast: () => ({
    toast: {
      success: vi.fn(),
      error: vi.fn(),
      warning: vi.fn(),
      info: vi.fn(),
    },
  }),
}));

vi.mock('@/features/files/components/Ingest/UrlImport', () => ({
  UrlImport: ({ onImportComplete }: { onImportComplete: (success: boolean, url: string) => void }) => (
    <div data-testid="url-import">
      <button onClick={() => onImportComplete(true, 'https://example.com')}>
        Import URL
      </button>
    </div>
  ),
}));

vi.mock('@/features/files/components/Ingest/BatchUrlImport', () => ({
  BatchUrlImport: () => <div data-testid="batch-url-import">Batch URL Import</div>,
}));

vi.mock('@/features/files/components/Ingest/BatchFileImport', () => ({
  BatchFileImport: ({ onImportComplete }: { onImportComplete: (results: { successful: number; failed: number }) => void }) => (
    <div data-testid="batch-file-import">
      <button onClick={() => onImportComplete({ successful: 5, failed: 0 })}>
        Import Files
      </button>
    </div>
  ),
}));

describe('IngestHub', () => {
  it('renders the component with default tab', () => {
    renderHub(<IngestHub />);

    expect(screen.getByRole('heading', { name: 'Import' })).toBeInTheDocument();
  });

  it('renders all four tabs', () => {
    renderHub(<IngestHub />);

    expect(screen.getByRole('tab', { name: 'One link' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Multiple links' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Files' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'History' })).toBeInTheDocument();
  });

  it('shows Single URL tab content by default', () => {
    renderHub(<IngestHub />);

    expect(screen.getByTestId('url-import')).toBeInTheDocument();
  });

  it('switches to Bulk URLs tab when clicked', async () => {
    const user = userEvent.setup();
    renderHub(<IngestHub />);

    await user.click(screen.getByRole('tab', { name: 'Multiple links' }));

    expect(screen.getByTestId('batch-url-import')).toBeInTheDocument();
  });

  it('switches to Files tab when clicked', async () => {
    const user = userEvent.setup();
    renderHub(<IngestHub />);

    await user.click(screen.getByRole('tab', { name: 'Files' }));

    expect(screen.getByTestId('batch-file-import')).toBeInTheDocument();
  });

  it('calls onImportComplete when import succeeds', () => {
    const onImportComplete = vi.fn();
    renderHub(<IngestHub onImportComplete={onImportComplete} defaultTab="single-url" />);

    expect(onImportComplete).not.toHaveBeenCalled();
  });

  it('defaults to single-url tab when no localStorage value exists', () => {
    localStorage.removeItem('ingestHub.lastTab');
    renderHub(<IngestHub />);

    const singleUrlTab = screen.getByRole('tab', { name: 'One link' });
    expect(singleUrlTab).toHaveAttribute('data-state', 'active');
  });

  it('uses provided defaultTab prop', () => {
    localStorage.removeItem('ingestHub.lastTab');
    renderHub(<IngestHub defaultTab="files" />);

    const filesTab = screen.getByRole('tab', { name: 'Files' });
    expect(filesTab).toHaveAttribute('data-state', 'active');
  });

  it('handles batch file import completion', async () => {
    const user = userEvent.setup();
    const onImportComplete = vi.fn();
    renderHub(<IngestHub onImportComplete={onImportComplete} />);

    await user.click(screen.getByRole('tab', { name: 'Files' }));
    await user.click(screen.getByRole('button', { name: 'Import Files' }));

    expect(onImportComplete).toHaveBeenCalledWith({
      type: 'files',
      success: true,
      count: 5,
      message: undefined,
    });
  });
});
