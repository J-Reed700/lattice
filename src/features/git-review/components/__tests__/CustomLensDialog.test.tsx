import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { ok, savedLensFixture } from '../../__tests__/fixtures';
import { CustomLensDialog } from '../CustomLensDialog';

describe('CustomLensDialog', () => {
  it('creates a custom rubric and supports loading criteria from a file on disk', async () => {
    const user = userEvent.setup();
    const saved = savedLensFixture({
      id: 'l-new',
      name: 'Board Memo',
      kind: 'custom',
      rubric: 'Verify executive summary clarity.',
    });
    const gitReviewSaveLens = vi.fn().mockResolvedValue(ok(saved));
    const selectFile = vi.fn().mockResolvedValue('/docs/rubric.md');
    const gitReviewReadRubricFile = vi.fn().mockResolvedValue(ok('Verify executive summary clarity.'));
    const onSaved = vi.fn();
    const onClose = vi.fn();

    renderWithApi(
      <CustomLensDialog lens={null} onClose={onClose} onSaved={onSaved} />,
      { gitReviewSaveLens, selectFile, gitReviewReadRubricFile },
    );

    const submit = screen.getByRole('button', { name: 'Create rubric' });
    expect(submit).toBeDisabled();

    await user.type(screen.getByLabelText('Name'), 'Board Memo');
    await user.click(screen.getByRole('button', { name: 'Load from file…' }));

    await waitFor(() => expect(screen.getByLabelText(/Rubric criteria/)).toHaveValue('Verify executive summary clarity.'));
    expect(submit).toBeEnabled();

    await user.click(submit);
    await waitFor(() => expect(gitReviewSaveLens).toHaveBeenCalledWith({
      id: null,
      name: 'Board Memo',
      kind: 'custom',
      rubric: 'Verify executive summary clarity.',
      position: null,
    }));
    expect(onSaved).toHaveBeenCalledWith(saved);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('edits and deletes an existing saved rubric', async () => {
    const user = userEvent.setup();
    const existing = savedLensFixture({ id: 'l-9', name: 'Contract Risk', kind: 'contract', rubric: 'Check indemnity.' });
    const gitReviewDeleteLens = vi.fn().mockResolvedValue(ok(null));
    const onDeleted = vi.fn();
    const onClose = vi.fn();

    renderWithApi(
      <CustomLensDialog lens={existing} onClose={onClose} onSaved={vi.fn()} onDeleted={onDeleted} />,
      { gitReviewDeleteLens },
    );

    expect(screen.getByLabelText('Name')).toHaveValue('Contract Risk');
    await user.click(screen.getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(gitReviewDeleteLens).toHaveBeenCalledWith('l-9'));
    expect(onDeleted).toHaveBeenCalledWith('l-9');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('does not bubble form submit events through portals into a parent dialog form', async () => {
    const user = userEvent.setup();
    const saved = savedLensFixture({ id: 'l-nested', name: 'Nested Check', kind: 'custom', rubric: 'Check facts.' });
    const gitReviewSaveLens = vi.fn().mockResolvedValue(ok(saved));
    const parentSubmit = vi.fn((event: { preventDefault: () => void }) => event.preventDefault());
    const onSaved = vi.fn();
    const onClose = vi.fn();

    renderWithApi(
      <form onSubmit={parentSubmit}>
        <CustomLensDialog lens={null} onClose={onClose} onSaved={onSaved} />
      </form>,
      { gitReviewSaveLens },
    );

    await user.type(screen.getByLabelText('Name'), 'Nested Check');
    await user.type(screen.getByLabelText(/Rubric criteria/), 'Check facts.');
    await user.click(screen.getByRole('button', { name: 'Create rubric' }));

    await waitFor(() => expect(gitReviewSaveLens).toHaveBeenCalledTimes(1));
    expect(parentSubmit).not.toHaveBeenCalled();
    expect(onSaved).toHaveBeenCalledWith(saved);
  });
});
