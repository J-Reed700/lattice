import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { lensFixture, ok, reviewFixture, savedLensFixture } from '../../__tests__/fixtures';
import { LensPicker } from '../LensPicker';

describe('LensPicker', () => {
  it('lists built-in lenses and saved rubrics and persists selection via gitReviewSetLens', async () => {
    const user = userEvent.setup();
    const saved = savedLensFixture({ id: 'l1', name: 'Legal MSA', kind: 'contract', rubric: 'Check liability caps.' });
    const gitReviewLenses = vi.fn().mockResolvedValue(ok([saved]));
    const gitReviewSetLens = vi.fn().mockResolvedValue(ok(reviewFixture({ lens: lensFixture({ kind: 'editorial' }) })));

    renderWithApi(
      <LensPicker reviewId="r1" value={lensFixture()} />,
      { gitReviewLenses, gitReviewSetLens },
    );

    await user.click(screen.getByRole('button', { name: 'Review lens: Auto' }));
    expect(await screen.findByText('Editorial')).toBeInTheDocument();
    expect(await screen.findByText('Legal MSA')).toBeInTheDocument();

    await user.click(screen.getByRole('option', { name: /Editorial/ }));
    await waitFor(() =>
      expect(gitReviewSetLens).toHaveBeenCalledWith('r1', { kind: 'editorial', name: null, rubric: null }),
    );
  });

  it('works in controlled mode for start dialogs without calling gitReviewSetLens', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const gitReviewSetLens = vi.fn();

    renderWithApi(
      <LensPicker value={lensFixture()} onChange={onChange} />,
      { gitReviewLenses: vi.fn().mockResolvedValue(ok([])), gitReviewSetLens },
    );

    await user.click(screen.getByRole('button', { name: 'Review lens: Auto' }));
    await user.click(screen.getByRole('option', { name: /Research/ }));
    expect(onChange).toHaveBeenCalledWith({ kind: 'research', name: null, rubric: null });
    expect(gitReviewSetLens).not.toHaveBeenCalled();
  });
});
